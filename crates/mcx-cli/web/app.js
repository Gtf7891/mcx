/* mcx 图形界面：所有操作都打到本机的 /api，和 CLI 共用同一份配置。 */
const S = {
  state: null,
  tab: 'launch',
  selected: localStorage.getItem('mcx.instance') || null,
  cat: 'mod',
  hits: [],
  versions: [],
  drawerProject: null,
  logSeq: 0,
  logLines: 0,
  autoScroll: true,
  translate: false,
  worlds: [],
  sort: 'relevance',
  version: '',
  tag: null,
};

const CATS = [
  { id: 'version', group: 'Minecraft', label: '游戏版本', icon: '▤', note: '官方清单。可选原版 / Fabric / Quilt，下载完自动建实例。' },
  { id: 'modpack', group: 'Minecraft', label: '整合包', icon: '▣', note: 'Modrinth .mrpack：自动建实例，铺开 mods、配置和覆盖文件。' },
  { id: 'mod', group: '社区资源', label: '模组', icon: '◈', note: '按当前实例的版本和加载器过滤，装进 mods/。' },
  { id: 'resourcepack', group: '社区资源', label: '资源包', icon: '◐', note: '装进 resourcepacks/，进游戏后在选项里启用。' },
  { id: 'shader', group: '社区资源', label: '光影', icon: '✦', note: '装进 shaderpacks/，需要 Iris / OptiFine 支持。' },
  { id: 'datapack', group: '社区资源', label: '数据包', icon: '◇', note: '装进某个世界的 datapacks/，安装时要选世界。' },
  { id: 'world', group: '本地', label: '世界', icon: '◍', note: '本地存档：备份成 zip，或从 zip 链接导入。' },
];

const CAT_GROUPS = ['Minecraft', '社区资源', '本地'];

const TAGS = {
  mod: [['optimization', '优化'], ['technology', '科技'], ['magic', '魔法'], ['adventure', '冒险'], ['decoration', '装饰'], ['library', '前置库']],
  modpack: [['adventure', '冒险'], ['technology', '科技'], ['magic', '魔法'], ['optimization', '优化'], ['quests', '任务']],
  resourcepack: [['16x', '16x'], ['32x', '32x'], ['64x', '64x'], ['realistic', '写实'], ['simplistic', '简约'], ['themed', '主题']],
  shader: [['realistic', '写实'], ['fantasy', '幻想'], ['cartoon', '卡通'], ['low', '低配'], ['high', '高配']],
  datapack: [['adventure', '冒险'], ['utility', '实用'], ['worldgen', '地形'], ['mobs', '生物']],
};

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text != null) node.textContent = text;
  return node;
};

function toast(text, kind = '') {
  const node = el('div', `toast ${kind}`, text);
  $('toasts').appendChild(node);
  setTimeout(() => {
    node.style.transition = 'opacity .25s ease, transform .25s ease';
    node.style.opacity = '0';
    node.style.transform = 'translateY(6px)';
    setTimeout(() => node.remove(), 260);
  }, 2600);
}

async function api(path, options) {
  const response = await fetch(path, options);
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const data = await response.json();
  if (data && data.error) throw new Error(data.error);
  return data;
}

function post(path, body) {
  return api(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body || {}),
  });
}

const gb = (mb) => `${(mb / 1024).toFixed(mb % 1024 === 0 ? 0 : 1)}G`;
const num = (value) => new Intl.NumberFormat('zh-CN').format(value || 0);

// ---------------------------------------------------------------- 分页

function setTab(tab) {
  S.tab = tab;
  document.querySelectorAll('.nav-item').forEach((node) => {
    node.classList.toggle('active', node.dataset.tab === tab);
  });
  document.querySelectorAll('.view').forEach((node) => {
    node.classList.toggle('active', node.id === `view-${tab}`);
  });
  const titles = {
    launch: ['启动', '选一个实例，按开始游戏'],
    download: ['下载', '游戏版本、整合包、模组、资源包、光影、数据包、世界'],
    settings: ['设置', '改完立即生效，和命令行改的是同一份配置'],
  };
  $('page-title').textContent = titles[tab][0];
  $('page-sub').textContent = titles[tab][1];
  if (tab === 'download') loadCategory();
  if (tab === 'settings') renderSettings(true);
}

document.querySelectorAll('.nav-item').forEach((node) => {
  node.addEventListener('click', () => setTab(node.dataset.tab));
});

// ---------------------------------------------------------------- 状态同步

async function refreshState() {
  let data;
  try {
    data = await api('/api/state');
  } catch (error) {
    return;
  }
  S.state = data;
  if (!data.instances.some((item) => item.id === S.selected)) {
    S.selected = data.instances[0] ? data.instances[0].id : null;
  }
  if (S.selected) localStorage.setItem('mcx.instance', S.selected);
  $('version-chip').textContent = `v${data.version}`;
  $('rail-home').textContent = data.home;
  $('rail-home').title = data.home;

  const game = data.game;
  const pill = $('rail-game');
  pill.classList.toggle('live', !!game);
  pill.querySelector('span').textContent = game ? `运行中 · ${game.name}` : '就绪';

  const job = $('job');
  job.hidden = !data.job;
  if (data.job) $('job-text').textContent = data.job;

  if (S.tab === 'launch') {
    renderInstances();
    if (!isEditingDetails()) renderDetail();
  }
  if (S.tab === 'settings' && !isEditingSettings()) renderSettings(false);
}

function isEditingDetails() {
  const active = document.activeElement;
  return active && $('detail-panel').contains(active) && /INPUT|TEXTAREA/.test(active.tagName);
}

function isEditingSettings() {
  const active = document.activeElement;
  return active && $('settings').contains(active) && /INPUT|SELECT|TEXTAREA/.test(active.tagName);
}

// ---------------------------------------------------------------- 启动页

function currentInstance() {
  if (!S.state) return null;
  return S.state.instances.find((item) => item.id === S.selected) || S.state.instances[0] || null;
}

function renderInstances() {
  const list = $('instance-list');
  const instances = S.state.instances;
  $('instance-count').textContent = `${instances.length} 个`;
  list.replaceChildren();

  if (!instances.length) {
    const empty = el('div', 'empty', '还没有实例。去「下载」装一个游戏版本，或导入整合包。');
    list.appendChild(empty);
    return;
  }

  for (const instance of instances) {
    const live = S.state.game && S.state.game.name === instance.name;
    const card = el('div', `instance${instance.id === S.selected ? ' selected' : ''}${live ? ' live' : ''}`);
    const top = el('div', 'instance-top');
    top.appendChild(el('div', 'instance-name', instance.name));
    top.appendChild(el('span', `tag ${instance.loader}`, instance.loader === 'vanilla' ? '原版' : instance.loader));
    if (live) top.appendChild(el('span', 'tag live', '运行中'));
    card.appendChild(top);
    const meta = el('div', 'instance-meta');
    meta.appendChild(el('span', '', instance.mc_version));
    meta.appendChild(
      el('span', '', instance.auto_memory ? `全局 ${S.state.config.effective.max}` : instance.memory.max),
    );
    meta.appendChild(el('span', '', `${instance.mods} 模组`));
    meta.appendChild(el('span', '', `${instance.worlds} 世界`));
    card.appendChild(meta);

    card.addEventListener('click', () => {
      S.selected = instance.id;
      localStorage.setItem('mcx.instance', instance.id);
      renderInstances();
      renderDetail();
    });
    card.addEventListener('dblclick', () => launch(instance.id));
    list.appendChild(card);
  }
}

function renderDetail() {
  const panel = $('detail-panel');
  const instance = currentInstance();
  panel.replaceChildren();
  if (!instance) {
    panel.appendChild(el('div', 'empty', '还没有实例'));
    return;
  }
  const live = S.state.game && S.state.game.name === instance.name;
  const config = S.state.config;

  const head = el('div', 'detail-head');
  const left = el('div');
  left.appendChild(el('h2', 'detail-title', instance.name));
  const sub = el('div', 'detail-sub');
  sub.appendChild(el('span', '', `Minecraft ${instance.mc_version}`));
  sub.appendChild(el('span', '', instance.loader === 'vanilla' ? '原版' : `${instance.loader} ${instance.loader_build || ''}`));
  sub.appendChild(el('span', '', instance.isolated ? '独立目录' : '共享目录'));
  left.appendChild(sub);
  head.appendChild(left);

  const actions = el('div', 'detail-actions');
  if (live) {
    const stop = el('button', 'danger', '结束游戏');
    stop.addEventListener('click', async () => {
      try {
        await post('/api/stop');
      } catch (error) {
        toast(error.message, 'bad');
      }
    });
    actions.appendChild(stop);
  }
  const launchBtn = el('button', 'primary', live ? '正在运行' : '开始游戏');
  launchBtn.disabled = live;
  launchBtn.addEventListener('click', () => launch(instance.id));
  const settingsBtn = el('button', 'ghost', '实例设置');
  settingsBtn.addEventListener('click', () => openInstanceSettings(instance));
  actions.appendChild(settingsBtn);
  actions.appendChild(launchBtn);
  head.appendChild(actions);
  panel.appendChild(head);

  const stats = el('div', 'stats');
  const memory = instance.auto_memory ? gb(config.effective.max_mb) : instance.memory.max;
  const entries = [
    [memory, '内存上限'],
    [instance.mods, '模组'],
    [instance.worlds, '存档'],
    [instance.player || config.player || 'Player', '玩家名'],
  ];
  for (const [value, label] of entries) {
    const stat = el('div', 'stat');
    const b = el('b', '', String(value));
    stat.appendChild(b);
    stat.appendChild(el('span', '', label));
    stats.appendChild(stat);
  }
  panel.appendChild(stats);

  // 主页面直接改玩家名，不用钻进设置页。
  const playerRow = el('div', 'player-row');
  playerRow.appendChild(el('span', 'player-label', '玩家名'));
  const playerInput = el('input', 'player-input');
  playerInput.type = 'text';
  playerInput.maxLength = 16;
  playerInput.value = instance.player || config.player || 'Player';
  playerInput.placeholder = 'Player';
  const commitPlayer = async () => {
    const value = playerInput.value.trim();
    if (value === (instance.player || config.player || '')) return;
    try {
      await saveConfig({ player: value });
    } catch (error) {
      toast(error.message, 'bad');
    }
  };
  playerInput.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') playerInput.blur();
  });
  playerInput.addEventListener('change', commitPlayer);
  playerRow.appendChild(playerInput);
  playerRow.appendChild(el('span', 'player-hint', '回车保存'));
  panel.appendChild(playerRow);

  const note = el('div', 'hint');
  note.textContent = live
    ? `游戏运行中${S.state.game ? `（${S.state.game.seconds} 秒）` : ''}，日志在右下角实时滚动。`
    : instance.java
      ? `Java：${instance.java}`
      : 'Java：按版本要求自动挑选';
  panel.appendChild(note);
}

async function launch(id) {
  try {
    await post('/api/launch', { id });
    toast('正在准备启动，详细进度看日志', 'ok');
    refreshState();
  } catch (error) {
    toast(error.message, 'bad');
  }
}

function parseMb(text) {
  const match = /^(\d+(?:\.\d+)?)\s*([gGmM]?)$/.exec(String(text).trim());
  if (!match) return null;
  return Math.round(Number(match[1]) * (/g/i.test(match[2]) ? 1024 : 1));
}

function openInstanceSettings(instance) {
  const backdrop = $('modal-backdrop');
  const modal = $('modal');
  modal.replaceChildren();
  backdrop.hidden = false;

  modal.appendChild(el('h3', '', `实例设置 · ${instance.name}`));
  modal.appendChild(el('div', 'sub', `${instance.mc_version} · ${instance.loader}`));

  let auto = instance.auto_memory;
  const autoField = el('div', 'field');
  autoField.appendChild(el('label', '', '内存'));
  const autoRow = el('div', 'row gap');
  autoRow.appendChild(el('span', '', '自动（跟随全局设置）'));
  autoRow.appendChild(toggle(auto, (checked) => {
    auto = checked;
    maxInput.disabled = checked;
    minInput.disabled = checked;
  }));
  autoField.appendChild(autoRow);
  modal.appendChild(autoField);

  const memoryField = (label, value) => {
    const field = el('div', 'field');
    field.appendChild(el('label', '', label));
    const input = el('input');
    input.type = 'text';
    input.value = value;
    input.disabled = auto;
    field.appendChild(input);
    modal.appendChild(field);
    return input;
  };
  const maxInput = memoryField('上限（如 8G）', instance.memory.max);
  const minInput = memoryField('下限（如 2G）', instance.memory.min);

  const javaField = el('div', 'field');
  javaField.appendChild(el('label', '', 'Java 路径（留空 = 自动）'));
  const javaInput = el('input');
  javaInput.type = 'text';
  javaInput.value = instance.java || '';
  javaInput.placeholder = '自动按版本要求挑选';
  javaField.appendChild(javaInput);
  modal.appendChild(javaField);

  const playerField = el('div', 'field');
  playerField.appendChild(el('label', '', '本实例玩家名（留空 = 全局）'));
  const playerInput = el('input');
  playerInput.type = 'text';
  playerInput.maxLength = 16;
  playerInput.value = instance.player || '';
  playerInput.placeholder = S.state.config.player || 'Player';
  playerField.appendChild(playerInput);
  modal.appendChild(playerField);

  let isolated = instance.isolated;
  const isolatedField = el('div', 'field');
  isolatedField.appendChild(el('label', '', '游戏目录'));
  const isolatedRow = el('div', 'row gap');
  isolatedRow.appendChild(el('span', '', '与其他实例分开管理'));
  isolatedRow.appendChild(toggle(isolated, (checked) => { isolated = checked; }));
  isolatedField.appendChild(isolatedRow);
  modal.appendChild(isolatedField);

  modal.appendChild(el('div', 'hint', '改完立即写入 instance.json；目录切换不会自动搬移旧存档。'));

  const foot = el('div', 'drawer-foot');
  const cancel = el('button', 'ghost', '取消');
  cancel.addEventListener('click', () => { backdrop.hidden = true; });
  const save = el('button', 'primary', '保存');
  save.addEventListener('click', async () => {
    const body = {
      id: instance.id,
      auto_memory: auto,
      java: javaInput.value.trim(),
      player: playerInput.value.trim(),
      isolated,
    };
    if (!auto) {
      const max = parseMb(maxInput.value);
      const min = parseMb(minInput.value);
      if (!max || !min) return toast('内存格式不对，试试 8G / 6144M', 'bad');
      if (min > max) return toast('下限不能大于上限', 'bad');
      body.memory_max_mb = max;
      body.memory_min_mb = min;
    }
    save.disabled = true;
    try {
      await post('/api/instance/config', body);
      backdrop.hidden = true;
      toast('实例设置已保存', 'ok');
      refreshState();
    } catch (error) {
      toast(error.message, 'bad');
      save.disabled = false;
    }
  });
  foot.appendChild(cancel);
  foot.appendChild(save);
  modal.appendChild(foot);
}

$('new-instance').addEventListener('click', () => {
  setTab('download');
  S.cat = 'version';
  renderCats();
  loadCategory();
});

// ---------------------------------------------------------------- 日志

function classify(line) {
  if (/^错误|^✗|Exception|error:|失败/.test(line)) return 'bad';
  if (/^✓/.test(line)) return 'ok';
  if (/^▶|^正在|^已就绪/.test(line)) return 'step';
  if (/\[#+\s*\]|%/.test(line)) return 'bar';
  return '';
}

function appendLog(lines) {
  const box = $('log');
  for (const line of lines) {
    const row = el('div', classify(line), line);
    box.appendChild(row);
    S.logLines += 1;
  }
  while (S.logLines > 1500) {
    box.removeChild(box.firstChild);
    S.logLines -= 1;
  }
  if (S.autoScroll) box.scrollTop = box.scrollHeight;
}

async function pollLogs() {
  try {
    const data = await api(`/api/logs?after=${S.logSeq}`);
    S.logSeq = data.next;
    if (data.lines.length) appendLog(data.lines);
  } catch (error) {
    /* 服务刚起来时忽略 */
  }
}

$('log').addEventListener('scroll', () => {
  const box = $('log');
  S.autoScroll = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
});
$('log-bottom').addEventListener('click', () => {
  const box = $('log');
  S.autoScroll = true;
  box.scrollTop = box.scrollHeight;
});
$('log-clear').addEventListener('click', () => {
  $('log').replaceChildren();
  S.logLines = 0;
});

// ---------------------------------------------------------------- 下载页

function renderCats() {
  const list = $('cat-list');
  list.replaceChildren();
  for (const group of CAT_GROUPS) {
    const cats = CATS.filter((cat) => cat.group === group);
    if (!cats.length) continue;
    const wrap = el('div', 'cat-group');
    wrap.appendChild(el('div', 'cat-group-title', group));
    for (const cat of cats) {
      const button = el('button', `cat${cat.id === S.cat ? ' active' : ''}`);
      button.appendChild(el('span', 'cat-icon', cat.icon));
      button.appendChild(el('span', '', cat.label));
      button.addEventListener('click', () => {
        if (S.cat !== cat.id) S.tag = null;
        S.cat = cat.id;
        renderCats();
        closeDrawer();
        loadCategory();
      });
      wrap.appendChild(button);
    }
    list.appendChild(wrap);
  }
  $('cat-note').textContent = (CATS.find((cat) => cat.id === S.cat) || {}).note || '';
  renderFilters();
}

function renderFilters() {
  const row = $('filter-row');
  row.replaceChildren();
  const cat = CATS.find((item) => item.id === S.cat) || {};
  $('results-title').textContent = cat.label || '结果';
  const instance = currentInstance();

  if (S.cat === 'version' || S.cat === 'world') {
    row.hidden = true;
    return;
  }
  row.hidden = false;

  const sortFilter = el('div', 'filter');
  sortFilter.appendChild(el('span', 'filter-label', '排序'));
  const seg = el('div', 'seg');
  for (const [id, label] of [['relevance', '综合'], ['downloads', '下载量'], ['updated', '最近更新']]) {
    const button = el('button', id === S.sort ? 'active' : '', label);
    button.addEventListener('click', () => {
      S.sort = id;
      renderFilters();
      loadCategory();
    });
    seg.appendChild(button);
  }
  sortFilter.appendChild(seg);
  row.appendChild(sortFilter);

  const versionFilter = el('div', 'filter');
  versionFilter.appendChild(el('span', 'filter-label', '版本'));
  const select = el('select');
  const options = [
    ['', instance ? `当前 ${instance.mc_version}` : '全部版本'],
    ['all', '全部版本'],
    ...['1.21.8', '1.21.4', '1.21.1', '1.20.4', '1.20.1', '1.19.2']
      .filter((version) => !instance || version !== instance.mc_version)
      .map((version) => [version, version]),
  ];
  for (const [value, label] of options) {
    const option = el('option', '', label);
    option.value = value;
    option.selected = S.version === value;
    select.appendChild(option);
  }
  select.addEventListener('change', () => {
    S.version = select.value;
    loadCategory();
  });
  versionFilter.appendChild(select);
  row.appendChild(versionFilter);

  const tags = TAGS[S.cat] || [];
  if (tags.length) {
    const tagFilter = el('div', 'filter');
    tagFilter.appendChild(el('span', 'filter-label', '标签'));
    const chips = el('div', 'chips');
    for (const [value, label] of tags) {
      const chip = el('button', `chip-btn${S.tag === value ? ' active' : ''}`, label);
      chip.addEventListener('click', () => {
        S.tag = S.tag === value ? null : value;
        renderFilters();
        loadCategory();
      });
      chips.appendChild(chip);
    }
    tagFilter.appendChild(chips);
    row.appendChild(tagFilter);
  }
}

async function loadCategory() {
  renderCats();
  if (!S.state) await refreshState();
  const instance = currentInstance();
  const query = $('search').value.trim();
  const box = $('results');
  box.replaceChildren();

  if (S.cat === 'world') {
    $('results-title').textContent = '世界';
    $('results-count').textContent = '';
    renderWorlds(box);
    return;
  }
  const loading = el('div', 'empty', '正在获取…');
  box.appendChild(loading);

  try {
    if (S.cat === 'version') {
      const data = await api(`/api/game-versions?query=${encodeURIComponent(query)}`);
      S.versions = data.versions || [];
      renderVersions();
    } else {
      const params = new URLSearchParams({ kind: S.cat, query });
      if (instance) params.set('instance', instance.id);
      if (S.sort) params.set('sort', S.sort);
      if (S.tag) params.set('category', S.tag);
      if (S.version) params.set('version', S.version);
      const data = await api(`/api/search?${params}`);
      S.hits = data.projects || [];
      renderHits();
      if (S.translate) translateHits();
    }
  } catch (error) {
    $('results-count').textContent = '';
    box.replaceChildren(el('div', 'empty', error.message));
  }
}

function compact(value) {
  if (!value) return '0';
  if (value >= 1000000) return `${(value / 1000000).toFixed(1)}M`;
  if (value >= 1000) return `${(value / 1000).toFixed(1)}K`;
  return String(value);
}

const LOADER_TAGS = ['fabric', 'forge', 'quilt', 'neoforge', 'liteloader', 'rift', 'minecraft'];

function resultTags(categories) {
  return (categories || [])
    .filter((tag) => !LOADER_TAGS.includes(tag.toLowerCase()))
    .slice(0, 3);
}

function renderHits() {
  const box = $('results');
  box.classList.remove('worlds');
  box.replaceChildren();
  $('results-empty').hidden = S.hits.length > 0;
  $('results-count').textContent = `${S.hits.length} 个项目`;
  for (const hit of S.hits) {
    const card = el('article', 'result');

    const icon = el('div', 'result-icon', (hit.title || '?').slice(0, 1));
    if (hit.icon_url) {
      const img = el('img');
      img.src = hit.icon_url;
      img.alt = '';
      img.loading = 'lazy';
      img.addEventListener('error', () => img.remove());
      icon.appendChild(img);
    }
    card.appendChild(icon);

    const body = el('div', 'result-body');
    const top = el('div', 'result-top');
    top.appendChild(el('div', 'result-title', hit.title));
    if (hit.author) top.appendChild(el('span', 'result-author', `by ${hit.author}`));
    body.appendChild(top);

    const desc = el('div', 'result-desc', hit.description || '');
    desc.dataset.project = hit.slug;
    body.appendChild(desc);

    const tags = resultTags(hit.categories);
    if (tags.length) {
      const tagRow = el('div', 'result-tags');
      for (const tag of tags) tagRow.appendChild(el('span', 'tag', tag));
      body.appendChild(tagRow);
    }

    const foot = el('div', 'result-foot');
    foot.appendChild(el('span', '', `↓ ${compact(hit.downloads)}`));
    if (hit.date_modified) foot.appendChild(el('span', '', `更新 ${hit.date_modified.slice(0, 10)}`));
    foot.appendChild(el('span', 'source-badge', 'Modrinth'));
    body.appendChild(foot);

    card.appendChild(body);
    card.addEventListener('click', () => openProject(hit));
    box.appendChild(card);
  }
}

async function translateHits() {
  if (!S.state || S.state.config.translate === 'off') {
    toast('先在设置里打开「结果翻译」', 'bad');
    return;
  }
  const texts = S.hits.slice(0, 10).map((hit) => hit.description || '');
  if (!texts.length) return;
  try {
    const data = await post('/api/translate', { texts });
    let changed = 0;
    (data.texts || []).forEach((text, index) => {
      const hit = S.hits[index] || {};
      if (text && text !== (hit.description || '')) changed += 1;
      const node = $('results').querySelector(`[data-project="${hit.slug}"]`);
      if (node) node.textContent = text;
    });
    if (!changed) {
      toast('模型没返回译文：确认 Ollama 在运行、模型名正确（默认 qwen2.5:0.5b）', 'bad');
    }
  } catch (error) {
    toast(`翻译失败：${error.message}`, 'bad');
  }
}

function renderVersions() {
  const box = $('results');
  box.classList.remove('worlds');
  box.replaceChildren();
  $('results-empty').hidden = S.versions.length > 0;
  $('results-count').textContent = `${S.versions.length} 个版本`;
  for (const version of S.versions) {
    const card = el('article', 'result');
    card.appendChild(el('div', 'result-icon', version.kind === 'release' ? '★' : '⌛'));

    const body = el('div', 'result-body');
    const top = el('div', 'result-top');
    top.appendChild(el('div', 'result-title', version.id));
    const kindLabel = { release: '正式版', snapshot: '快照', old_beta: 'Beta', old_alpha: 'Alpha' }[version.kind] || version.kind;
    top.appendChild(el('span', 'tag', kindLabel));
    body.appendChild(top);
    body.appendChild(el('div', 'result-desc', '点击选择加载器（原版 / Fabric / Quilt）并创建实例'));

    const foot = el('div', 'result-foot');
    if (version.released) foot.appendChild(el('span', '', `发布 ${version.released.slice(0, 10)}`));
    foot.appendChild(el('span', 'source-badge', 'Mojang'));
    body.appendChild(foot);

    card.appendChild(body);
    card.addEventListener('click', () => openVersionModal(version));
    box.appendChild(card);
  }
}

function renderWorlds(box) {
  const instance = currentInstance();
  box.classList.add('worlds');
  if (!instance) {
    box.appendChild(el('div', 'empty', '先创建一个实例'));
    return;
  }
  const head = el('div', 'hint', `「${instance.name}」的存档`);
  box.appendChild(head);
  const list = el('div');
  list.id = 'world-list';
  box.appendChild(list);

  const importRow = el('div', 'field');
  importRow.style.marginTop = '18px';
  importRow.appendChild(el('label', '', '从 zip 链接 / 本地路径导入'));
  const input = el('input');
  input.type = 'text';
  input.id = 'world-source';
  input.placeholder = 'https://…/world.zip 或 D:\\backup\\world.zip';
  importRow.appendChild(input);
  const actions = el('div', 'row gap');
  actions.style.marginTop = '8px';
  const importBtn = el('button', 'primary', '导入到该实例');
  importBtn.addEventListener('click', async () => {
    const source = $('world-source').value.trim();
    if (!source) return toast('先填链接', 'bad');
    try {
      await post('/api/world/import', { instance: instance.id, source });
      toast('已开始导入，进度看日志', 'ok');
    } catch (error) {
      toast(error.message, 'bad');
    }
  });
  actions.appendChild(importBtn);
  importRow.appendChild(actions);
  box.appendChild(importRow);

  api(`/api/worlds?instance=${instance.id}`).then((data) => {
    S.worlds = data.worlds || [];
    list.replaceChildren();
    if (!S.worlds.length) {
      list.appendChild(el('div', 'empty', '还没有存档，进游戏建一个世界就能在这里备份'));
      return;
    }
    for (const world of S.worlds) {
      const row = el('div', 'world-row');
      row.appendChild(el('b', '', world));
      const button = el('button', 'ghost mini', '备份 zip');
      button.addEventListener('click', async () => {
        try {
          await post('/api/world/export', { instance: instance.id, world });
          toast(`正在备份「${world}」`, 'ok');
        } catch (error) {
          toast(error.message, 'bad');
        }
      });
      row.appendChild(button);
      list.appendChild(row);
    }
  });
}

// 抽屉：先选版本、再选装到哪
function closeDrawer() {
  S.drawerProject = null;
  $('drawer').hidden = true;
  document.querySelector('.download-grid').classList.remove('open');
}

async function openProject(hit) {
  const drawer = $('drawer');
  S.drawerProject = hit;
  drawer.hidden = false;
  document.querySelector('.download-grid').classList.add('open');
  drawer.replaceChildren();
  drawer.appendChild(el('h3', '', hit.title));
  drawer.appendChild(el('div', 'hint', CATS.find((cat) => cat.id === S.cat).label));
  drawer.appendChild(el('div', 'desc', hit.description || ''));
  drawer.appendChild(el('div', 'hint', '正在读取可用版本…'));

  const instance = currentInstance();
  const params = new URLSearchParams({ project: hit.slug, kind: S.cat });
  if (instance) params.set('instance', instance.id);

  let versions = [];
  try {
    const data = await api(`/api/project?${params}`);
    versions = data.versions || [];
  } catch (error) {
    drawer.appendChild(el('div', 'hint', error.message));
    return;
  }

  drawer.replaceChildren();
  drawer.appendChild(el('h3', '', hit.title));
  drawer.appendChild(el('div', 'hint', `${CATS.find((cat) => cat.id === S.cat).label} · ${versions.length} 个版本`));
  drawer.appendChild(el('div', 'desc', hit.description || ''));

  const versionField = el('div', 'field');
  versionField.appendChild(el('label', '', '安装哪个版本'));
  const versionSelect = el('select');
  if (!versions.length) {
    versionSelect.appendChild(new Option('没有适配当前实例的版本', ''));
  }
  for (const version of versions) {
    const suffix = version.game_versions.slice(0, 2).join(' ') || version.loaders.join(' ');
    versionSelect.appendChild(new Option(`${version.number}  ·  ${suffix}`, version.id));
  }
  versionField.appendChild(versionSelect);
  drawer.appendChild(versionField);

  let nameInput = null;
  let instanceSelect = null;
  let worldSelect = null;

  if (S.cat === 'modpack') {
    const field = el('div', 'field');
    field.appendChild(el('label', '', '新实例的名字'));
    nameInput = el('input');
    nameInput.type = 'text';
    nameInput.value = hit.title.replace(/[\\/:*?"<>|]/g, ' ').slice(0, 32);
    field.appendChild(nameInput);
    drawer.appendChild(field);

    const loaderNote = el('div', 'hint', '整合包会按它自带的依赖创建实例；Forge / NeoForge 整合包暂不支持。');
    drawer.appendChild(loaderNote);
  } else {
    const field = el('div', 'field');
    field.appendChild(el('label', '', '装到哪个实例'));
    instanceSelect = el('select');
    for (const item of S.state.instances) {
      instanceSelect.appendChild(
        new Option(`${item.name} · ${item.mc_version} ${item.loader}`, item.id),
      );
    }
    if (instance) instanceSelect.value = instance.id;
    field.appendChild(instanceSelect);
    drawer.appendChild(field);

    if (S.cat === 'datapack') {
      const worldField = el('div', 'field');
      worldField.appendChild(el('label', '', '装进哪个世界'));
      worldSelect = el('select');
      worldField.appendChild(worldSelect);
      drawer.appendChild(worldField);
      const loadWorlds = async () => {
        worldSelect.replaceChildren();
        try {
          const data = await api(`/api/worlds?instance=${instanceSelect.value}`);
          const worlds = data.worlds || [];
          if (!worlds.length) {
            worldSelect.appendChild(new Option('这个实例还没有世界', ''));
            return;
          }
          for (const world of worlds) worldSelect.appendChild(new Option(world, world));
        } catch (error) {
          worldSelect.appendChild(new Option(error.message, ''));
        }
      };
      instanceSelect.addEventListener('change', loadWorlds);
      loadWorlds();
    }
  }

  const foot = el('div', 'drawer-foot');
  const cancel = el('button', 'ghost', '取消');
  cancel.addEventListener('click', closeDrawer);
  const install = el('button', 'primary', S.cat === 'modpack' ? '下载并创建实例' : '安装到这个实例');
  install.addEventListener('click', async () => {
    install.disabled = true;
    install.textContent = '已提交…';
    try {
      if (S.cat === 'modpack') {
        await post('/api/modpack', {
          project: hit.slug,
          version: versionSelect.value,
          name: nameInput.value.trim(),
          title: hit.title,
        });
        toast('整合包开始下载，进度看日志', 'ok');
      } else {
        await post('/api/install', {
          kind: S.cat,
          project: hit.slug,
          version: versionSelect.value,
          instance: instanceSelect.value,
          world: worldSelect ? worldSelect.value : null,
          title: hit.title,
        });
        toast('安装已开始，进度看日志', 'ok');
      }
      closeDrawer();
      refreshState();
    } catch (error) {
      toast(error.message, 'bad');
      install.disabled = false;
      install.textContent = '重试';
    }
  });
  foot.appendChild(cancel);
  foot.appendChild(install);
  drawer.appendChild(foot);
}

function openVersionModal(version) {
  const backdrop = $('modal-backdrop');
  const modal = $('modal');
  modal.replaceChildren();
  backdrop.hidden = false;

  modal.appendChild(el('h3', '', `下载 Minecraft ${version.id}`));
  modal.appendChild(el('div', 'sub', `${version.kind === 'release' ? '正式版' : version.kind} · ${version.released ? version.released.slice(0, 10) : ''}`));

  const loaderField = el('div', 'field');
  loaderField.appendChild(el('label', '', '加载器'));
  const seg = el('div', 'seg');
  let loader = 'vanilla';
  for (const [id, label] of [['vanilla', '原版'], ['fabric', 'Fabric'], ['quilt', 'Quilt'], ['forge', 'Forge'], ['neoforge', 'NeoForge']]) {
    const button = el('button', id === loader ? 'active' : '', label);
    button.addEventListener('click', () => {
      loader = id;
      seg.querySelectorAll('button').forEach((node) => node.classList.remove('active'));
      button.classList.add('active');
      nameInput.value = id === 'vanilla' ? version.id : `${version.id} ${label}`;
    });
    seg.appendChild(button);
  }
  loaderField.appendChild(seg);
  modal.appendChild(loaderField);

  const nameField = el('div', 'field');
  nameField.appendChild(el('label', '', '实例名'));
  const nameInput = el('input');
  nameInput.type = 'text';
  nameInput.value = version.id;
  nameField.appendChild(nameInput);
  modal.appendChild(nameField);

  modal.appendChild(el('div', 'hint', '会新开一个实例，拉齐 jar、依赖和 4000 多个资源文件；进度在「启动」页的日志里。'));

  const foot = el('div', 'drawer-foot');
  const cancel = el('button', 'ghost', '取消');
  cancel.addEventListener('click', () => {
    backdrop.hidden = true;
  });
  const go = el('button', 'primary', '下载并创建实例');
  go.addEventListener('click', async () => {
    go.disabled = true;
    try {
      await post('/api/install-version', {
        mc: version.id,
        loader,
        name: nameInput.value.trim() || version.id,
      });
      backdrop.hidden = true;
      toast('开始下载，进度看日志', 'ok');
      setTab('launch');
      refreshState();
    } catch (error) {
      toast(error.message, 'bad');
      go.disabled = false;
    }
  });
  foot.appendChild(cancel);
  foot.appendChild(go);
  modal.appendChild(foot);
}

$('modal-backdrop').addEventListener('click', (event) => {
  if (event.target === $('modal-backdrop')) $('modal-backdrop').hidden = true;
});

$('search-btn').addEventListener('click', loadCategory);
$('search').addEventListener('keydown', (event) => {
  if (event.key === 'Enter') loadCategory();
});

$('translate-toggle').addEventListener('change', async (event) => {
  S.translate = event.target.checked;
  const mode = S.translate ? localStorage.getItem('mcx.translateMode') || 'local' : 'off';
  try {
    await saveConfig({ translate: mode });
    if (S.translate) translateHits();
    else if (S.cat !== 'version' && S.cat !== 'world') loadCategory();
  } catch (error) {
    toast(error.message, 'bad');
  }
});

document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape') return;
  if (!$('modal-backdrop').hidden) {
    $('modal-backdrop').hidden = true;
    return;
  }
  if (!$('drawer').hidden) closeDrawer();
});

// ---------------------------------------------------------------- 设置页

async function saveConfig(partial) {
  const data = await post('/api/config', partial);
  if (S.state) {
    Object.assign(S.state.config, partial);
    if (partial.memory_max_mb != null) {
      S.state.config.effective.max_mb = partial.memory_max_mb;
      S.state.config.effective.max = gb(partial.memory_max_mb);
    }
    if (partial.memory_min_mb != null) {
      S.state.config.effective.min_mb = partial.memory_min_mb;
      S.state.config.effective.min = gb(partial.memory_min_mb);
    }
  }
  toast('已保存，立即生效', 'ok');
  return data;
}

function settingRow(title, hint, cli, control) {
  const row = el('div', 'setting');
  const left = el('div');
  left.appendChild(el('div', 'setting-label', title));
  left.appendChild(el('div', 'setting-hint', hint));
  if (cli) left.appendChild(el('div', 'setting-cli', cli));
  row.appendChild(left);
  const right = el('div', 'control');
  right.appendChild(control);
  row.appendChild(right);
  return row;
}

function toggle(checked, onChange) {
  const label = el('label', 'switch');
  const input = el('input');
  input.type = 'checkbox';
  input.checked = checked;
  const track = el('span', 'track');
  track.appendChild(el('span', 'knob'));
  label.appendChild(input);
  label.appendChild(track);
  input.addEventListener('change', () => onChange(input.checked, input));
  return label;
}

function slider({ min, max, step, value, disabled, onInput, onChange }) {
  const wrap = el('div', 'range-row');
  const input = el('input');
  input.type = 'range';
  input.min = min;
  input.max = max;
  input.step = step;
  input.value = value;
  input.disabled = !!disabled;
  const label = el('span', 'value', gb(Number(value)));
  const paint = () => {
    const percent = ((input.value - input.min) / (input.max - input.min)) * 100;
    input.style.setProperty('--fill', `${percent}%`);
    label.textContent = gb(Number(input.value));
  };
  paint();
  input.addEventListener('input', () => {
    paint();
    onInput && onInput(Number(input.value));
  });
  input.addEventListener('change', () => onChange(Number(input.value)));
  wrap.appendChild(input);
  wrap.appendChild(label);
  return wrap;
}

function renderSettings(force) {
  if (!force && isEditingSettings()) return;
  if (!S.state) return;
  const box = $('settings');
  const config = S.state.config;
  const total = config.total_ram_mb || 8192;
  const maxCeiling = Math.min(Math.floor((total * 0.85) / 512) * 512, 32768);
  const maxValue = config.effective.max_mb || 4096;
  const minValue = config.effective.min_mb || 1024;

  box.replaceChildren();

  const memoryGroup = el('div', 'group');
  memoryGroup.appendChild(el('div', 'group-title', '内存'));
  memoryGroup.appendChild(
    settingRow(
      '按物理内存自动分配',
      `本机 ${(total / 1024).toFixed(1)} GB，开 = 取一半并夹在 2–16G（当前自动值 ${gb(config.auto.max_mb)}）`,
      'mcx config set --auto-memory on',
      toggle(config.memory_auto, async (checked) => {
        try {
          await saveConfig({ memory_auto: checked });
          renderSettings(true);
        } catch (error) {
          toast(error.message, 'bad');
        }
      }),
    ),
  );

  const maxRow = settingRow(
    '内存上限',
    '关掉自动后生效。给整合包 / 光影留余量，别超过物理内存的 85%。',
    'mcx config set --memory 8G',
    slider({
      min: 1024,
      max: maxCeiling,
      step: 512,
      value: maxValue,
      disabled: config.memory_auto,
      onChange: async (value) => {
        try {
          await saveConfig({ memory_max_mb: value, memory_auto: false });
          renderSettings(true);
        } catch (error) {
          toast(error.message, 'bad');
        }
      },
    }),
  );
  memoryGroup.appendChild(maxRow);

  memoryGroup.appendChild(
    settingRow(
      '初始堆',
      '启动时先占这么多，太低会频繁 GC，一般给上限的 1/4。',
      'mcx config set --min-memory 2G',
      slider({
        min: 512,
        max: Math.max(2048, Math.min(maxValue, 8192)),
        step: 256,
        value: minValue,
        disabled: config.memory_auto,
        onChange: async (value) => {
          try {
            await saveConfig({ memory_min_mb: value, memory_auto: false });
            renderSettings(true);
          } catch (error) {
            toast(error.message, 'bad');
          }
        },
      }),
    ),
  );
  box.appendChild(memoryGroup);

  const account = el('div', 'group');
  account.appendChild(el('div', 'group-title', '账户'));
  const playerField = el('div');
  playerField.className = 'inline';
  const playerInput = el('input');
  playerInput.type = 'text';
  playerInput.value = config.player || '';
  playerInput.placeholder = 'Player';
  playerInput.addEventListener('change', async () => {
    try {
      await saveConfig({ player: playerInput.value });
    } catch (error) {
      toast(error.message, 'bad');
    }
  });
  playerField.appendChild(playerInput);
  account.appendChild(
    settingRow(
      '离线玩家名',
      '没登录微软账户时用这个名字进游戏。',
      'mcx config set --player Steve',
      playerField,
    ),
  );
  box.appendChild(account);

  const javaGroup = el('div', 'group');
  javaGroup.appendChild(el('div', 'group-title', 'Java 与下载'));
  const javaField = el('div', 'inline');
  const javaInput = el('input');
  javaInput.type = 'text';
  javaInput.value = config.java || '';
  javaInput.placeholder = '自动选择';
  javaInput.addEventListener('change', async () => {
    try {
      await saveConfig({ java: javaInput.value });
      toast(javaInput.value ? '已固定 Java 路径' : '已改回自动选择', 'ok');
    } catch (error) {
      toast(error.message, 'bad');
    }
  });
  const autoJava = el('button', 'ghost mini', '自动');
  autoJava.addEventListener('click', async () => {
    javaInput.value = '';
    try {
      await saveConfig({ java: '' });
      toast('已改回自动选择', 'ok');
    } catch (error) {
      toast(error.message, 'bad');
    }
  });
  javaField.appendChild(javaInput);
  javaField.appendChild(autoJava);
  javaGroup.appendChild(
    settingRow(
      'Java 路径',
      '留空就按版本要求自动挑（1.21 要 Java 21）。',
      'mcx config set --java "C:\\…\\java.exe"',
      javaField,
    ),
  );

  const sourceSeg = el('div', 'seg');
  for (const [id, label] of [['auto', '自动'], ['official', '官方'], ['mirror', '镜像']]) {
    const button = el('button', id === config.source ? 'active' : '', label);
    button.addEventListener('click', async () => {
      try {
        await saveConfig({ source: id });
        renderSettings(true);
      } catch (error) {
        toast(error.message, 'bad');
      }
    });
    sourceSeg.appendChild(button);
  }
  javaGroup.appendChild(
    settingRow(
      '下载源',
      '国内镜像优先，失败回官方；也可以只用一个源。',
      'mcx config set --source auto',
      sourceSeg,
    ),
  );
  box.appendChild(javaGroup);

  const uiGroup = el('div', 'group');
  uiGroup.appendChild(el('div', 'group-title', '界面'));
  const translateSeg = el('div', 'seg');
  for (const [id, label] of [['off', '关闭'], ['online', '在线'], ['local', '本地模型']]) {
    const button = el('button', id === config.translate ? 'active' : '', label);
    button.addEventListener('click', async () => {
      try {
        await saveConfig({ translate: id });
        if (id !== 'off') localStorage.setItem('mcx.translateMode', id);
        S.translate = id !== 'off';
        $('translate-toggle').checked = S.translate;
        renderSettings(true);
        if (id !== 'off') translateHits();
      } catch (error) {
        toast(error.message, 'bad');
      }
    });
    translateSeg.appendChild(button);
  }
  uiGroup.appendChild(
    settingRow(
      '结果翻译',
      '把 Modrinth 的英文简介翻成中文：在线走 Google，本地走本机 Ollama；失败一律显示原文。',
      'mcx config set --translate local',
      translateSeg,
    ),
  );

  if (config.translate === 'local') {
    const localBox = el('div', 'local-translate');
    const endpointInput = el('input');
    endpointInput.type = 'text';
    endpointInput.value = config.translate_endpoint || '';
    endpointInput.placeholder = 'http://127.0.0.1:11434';
    const modelInput = el('input');
    modelInput.type = 'text';
    modelInput.value = config.translate_model || '';
    modelInput.placeholder = 'qwen2.5:0.5b';
    const save = el('button', 'ghost mini', '保存本地模型');
    save.addEventListener('click', async () => {
      try {
        await saveConfig({
          translate_endpoint: endpointInput.value.trim(),
          translate_model: modelInput.value.trim(),
        });
        toast('本地模型已保存', 'ok');
        renderSettings(true);
      } catch (error) {
        toast(error.message, 'bad');
      }
    });
    const line = el('div', 'inline');
    line.appendChild(endpointInput);
    line.appendChild(modelInput);
    localBox.appendChild(line);
    localBox.appendChild(save);
    uiGroup.appendChild(
      settingRow(
        '本地模型',
        '先 ollama serve，再 ollama pull 一个模型。地址填根地址，不要带 /api。',
        'mcx config set --translate-endpoint http://127.0.0.1:11434 --translate-model qwen2.5:0.5b',
        localBox,
      ),
    );
  }
  uiGroup.appendChild(
    settingRow(
      '列表动画',
      '终端界面的滚动缓动；图形界面不需要它。',
      'mcx config set --animation off',
      toggle(config.animation, async (checked) => {
        try {
          await saveConfig({ animation: checked });
        } catch (error) {
          toast(error.message, 'bad');
        }
      }),
    ),
  );
  box.appendChild(uiGroup);

  const foot = el('div', 'hint');
  foot.style.margin = '4px 4px 24px';
  foot.textContent = '所有设置都存在 config.json，命令行 mcx config show 看到的是同一份。';
  box.appendChild(foot);

  $('translate-toggle').checked = config.translate !== 'off';
  S.translate = config.translate !== 'off';
}

// ---------------------------------------------------------------- 启动

(async function start() {
  renderCats();
  await refreshState();
  await pollLogs();
  setTab('launch');
  setInterval(refreshState, 1500);
  setInterval(pollLogs, 700);
})();
