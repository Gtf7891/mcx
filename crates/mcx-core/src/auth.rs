use crate::error::{Error, Result};
use crate::paths::DataDirs;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

/// 微软公开的 Minecraft 启动器客户端 ID；可以在设置里换成本自己的。
pub const DEFAULT_CLIENT_ID: &str = "c36a9fb6-4f2a-41ff-90bd-ae7cc92031eb";
const DEVICE_CODE_URL: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const SCOPE: &str = "XboxLive.signin offline_access";
const KEYRING_SERVICE: &str = "mcx";
const KEYRING_USER: &str = "microsoft-refresh";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthSession {
    pub name: String,
    pub uuid: String,
    pub access_token: String,
    /// `msa` for Microsoft accounts, `legacy` for offline.
    pub user_type: String,
    #[serde(default)]
    pub xuid: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub user_properties: String,
    /// Unix 秒；离线账号为 0。
    #[serde(default)]
    pub expires_at: u64,
}

impl AuthSession {
    /// Offline identity. No handshake; deterministic UUID so worlds keep their player data.
    pub fn offline(name: &str) -> Self {
        Self {
            name: name.to_string(),
            uuid: offline_uuid(name),
            access_token: "0".into(),
            user_type: "legacy".into(),
            xuid: None,
            client_id: None,
            user_properties: "{}".into(),
            expires_at: 0,
        }
    }

    pub fn is_offline(&self) -> bool {
        self.user_type == "legacy"
    }
}

/// 磁盘上的账号缓存：只放短期 access token，refresh token 进系统钥匙串。
#[derive(Serialize, Deserialize)]
struct AuthFile {
    session: AuthSession,
    #[serde(default)]
    refresh_token: Option<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn auth_path(dirs: &DataDirs) -> std::path::PathBuf {
    dirs.root.join("auth.json")
}

/// 登录用的 device code 流程：终端给个短码，用户在浏览器里确认。
pub async fn login<F>(
    dirs: &DataDirs,
    http: &reqwest::Client,
    client_id: &str,
    mut log: F,
) -> Result<AuthSession>
where
    F: FnMut(String),
{
    let device: Value = http
        .post(DEVICE_CODE_URL)
        .form(&[("client_id", client_id), ("scope", SCOPE)])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let device_code = field(&device, "device_code")?;
    let interval = device["interval"].as_u64().unwrap_or(5).max(1);
    let deadline = now() + device["expires_in"].as_u64().unwrap_or(900);
    log(
        device["message"]
            .as_str()
            .unwrap_or("请在浏览器打开 microsoft.com/link 并输入下面的代码")
            .to_string(),
    );
    log(format!(
        "网址 {}　代码 {}",
        device["verification_uri"].as_str().unwrap_or("https://microsoft.com/link"),
        device["user_code"].as_str().unwrap_or("")
    ));

    let mut wait = interval;
    loop {
        if now() >= deadline {
            return Err(Error::msg("微软登录超时，请重新执行 mcx login"));
        }
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        let response = http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", client_id),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", device_code.as_str()),
            ])
            .send()
            .await?;
        let status = response.status();
        let body: Value = response.json().await?;
        if status.is_success() {
            return exchange(dirs, http, client_id, &body, &mut log).await;
        }
        match body["error"].as_str().unwrap_or("") {
            "authorization_pending" => continue,
            "slow_down" => wait += 5,
            other => {
                return Err(Error::msg(format!(
                    "微软登录失败（{other}）：{}",
                    body["error_description"].as_str().unwrap_or("")
                )))
            }
        }
    }
}

/// 先拿微软令牌，再依次换 Xbox / XSTS / Minecraft 令牌。
async fn exchange<F>(
    dirs: &DataDirs,
    http: &reqwest::Client,
    client_id: &str,
    token: &Value,
    log: &mut F,
) -> Result<AuthSession>
where
    F: FnMut(String),
{
    let access = field(token, "access_token")?;
    let refresh = field(token, "refresh_token")?;
    let expires_at = now() + token["expires_in"].as_u64().unwrap_or(3600);

    log("正在验证 Xbox 账号…".to_string());
    let xbl: Value = post_json(
        http,
        "https://user.auth.xboxlive.com/user/authenticate",
        &json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={access}")
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT"
        }),
    )
    .await?;
    let xbl_token = field(&xbl, "Token")?;
    let uhs = xbl["DisplayClaims"]["xui"]
        .get(0)
        .and_then(|x| x["uhs"].as_str())
        .ok_or_else(|| Error::msg("Xbox 返回里没有用户哈希"))?
        .to_string();
    let xuid = xbl["DisplayClaims"]["xui"]
        .get(0)
        .and_then(|x| x["xid"].as_str())
        .map(str::to_string);

    let xsts: Value = post_json(
        http,
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        &json!({
            "Properties": {
                "SandboxId": "RETAIL",
                "UserTokens": [xbl_token]
            },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT"
        }),
    )
    .await
    .map_err(|err| {
        Error::msg(format!(
            "{err}（Xbox 账号可能未创建、未成年或所在地区不支持）"
        ))
    })?;
    let xsts_token = field(&xsts, "Token")?;

    log("正在获取 Minecraft 档案…".to_string());
    let minecraft: Value = post_json(
        http,
        "https://api.minecraftservices.com/authentication/login_with_xbox",
        &json!({ "identityToken": format!("XBL3.0 x={uhs};{xsts_token}") }),
    )
    .await?;
    let access_token = field(&minecraft, "access_token")?;

    let profile: Value = http
        .get("https://api.minecraftservices.com/minecraft/profile")
        .bearer_auth(&access_token)
        .send()
        .await?
        .error_for_status()
        .map_err(|_| Error::msg("这个微软账号没有 Minecraft Java 版"))?
        .json()
        .await?;

    let session = AuthSession {
        name: field(&profile, "name")?,
        uuid: field(&profile, "id")?,
        access_token,
        user_type: "msa".into(),
        xuid,
        client_id: Some(client_id.to_string()),
        user_properties: "{}".into(),
        expires_at,
    };
    save(dirs, &session, Some(&refresh))?;
    Ok(session)
}

/// 启动时取账号：没过期直接用，过期就用 refresh token 续。
pub async fn current(dirs: &DataDirs, http: &reqwest::Client) -> Option<AuthSession> {
    let file = load_file(dirs)?;
    if file.session.expires_at > now() + 120 {
        return Some(file.session);
    }
    let refresh = keyring_get().or(file.refresh_token)?;
    let client_id = file
        .session
        .client_id
        .clone()
        .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string());
    let response = http
        .post(TOKEN_URL)
        .form(&[
            ("client_id", client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
            ("scope", SCOPE),
        ])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().await.ok()?;
    let mut log = |_line: String| {};
    exchange(dirs, http, &client_id, &body, &mut log).await.ok()
}

pub fn saved(dirs: &DataDirs) -> Option<AuthSession> {
    load_file(dirs).map(|file| file.session)
}

pub fn logout(dirs: &DataDirs) -> Result<()> {
    let path = auth_path(dirs);
    if path.is_file() {
        std::fs::remove_file(path)?;
    }
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) {
        let _ = entry.delete_credential();
    }
    Ok(())
}

fn save(dirs: &DataDirs, session: &AuthSession, refresh: Option<&str>) -> Result<()> {
    let mut file = AuthFile {
        session: session.clone(),
        refresh_token: None,
    };
    if let Some(token) = refresh {
        if !keyring_set(token) {
            // 没有可用的系统钥匙串（少见），退回文件并限制权限。
            file.refresh_token = Some(token.to_string());
        }
    }
    std::fs::create_dir_all(&dirs.root)?;
    let raw = serde_json::to_vec_pretty(&file)?;
    let path = auth_path(dirs);
    std::fs::write(&path, raw)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn load_file(dirs: &DataDirs) -> Option<AuthFile> {
    let raw = std::fs::read_to_string(auth_path(dirs)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn keyring_set(token: &str) -> bool {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .and_then(|entry| entry.set_password(token))
        .is_ok()
}

fn keyring_get() -> Option<String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .ok()?
        .get_password()
        .ok()
}

fn field(value: &Value, key: &str) -> Result<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Error::msg(format!("微软返回缺少 {key}：{value}")))
}

async fn post_json(http: &reqwest::Client, url: &str, body: &Value) -> Result<Value> {
    let response = http.post(url).json(body).send().await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        return Err(Error::msg(format!("{url} 返回 {status}：{text}")));
    }
    Ok(serde_json::from_str(&text)?)
}

/// Vanilla offline UUID: MD5("OfflinePlayer:<name>") with version/variant bits patched.
pub fn offline_uuid(name: &str) -> String {
    let digest = md5::compute(format!("OfflinePlayer:{name}").as_bytes());
    let mut bytes = digest.0;
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_uuid_is_stable() {
        // Known value for the vanilla offline algorithm.
        assert_eq!(offline_uuid("Notch"), offline_uuid("Notch"));
        assert_eq!(offline_uuid("Notch"), "b50ad385-829d-3141-a216-7e7d7539ba7f");
    }
}
