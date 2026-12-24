'use strict';
// What the assistant can do besides talking: built-in functions by category,
// services of others (MCP), and the user's own addresses.

const abilities = {
  weather: {name: '天气', symbol: 'CloudSun', tone: 'green', about: '城市实况与预报', page: 'weather', functions: [
    ['weather', '天气查询', '实况与未来 10 天预报，例如“明天上海会下雨吗”']]},
  quotes: {name: '行情', symbol: 'ChartNoAxesCombined', tone: 'blue', about: '股票、基金、外汇、贵金属与加密货币', page: 'quotes', functions: [
    ['quote', '最新报价', '例如“茅台股价多少”“黄金多少钱”'], ['quote_history', '近一日走势', '例如“黄金今天走势怎么样”']]},
  music: {name: '音乐', symbol: 'Music4', tone: 'orange', about: '点歌与播放控制', page: 'music', functions: [
    ['music_control', '点歌与播放控制', '例如“放一首晴天”“来点适合下雨天听的歌”'], ['music_status', '播放状态', '例如“现在放的是谁的歌”']]},
  memory: {name: '记忆', symbol: 'BrainCircuit', tone: '', about: '长期记忆与历史对话', page: 'memory', functions: [
    ['memory_find', '记忆检索', '按内容、读音或时间查找，例如“上周我说车停在哪里”']]},
};
let endpoints = null, mcp = null, toolInfo = null, openService = '';
let trying = null;

pages.tools = {
  title: '工具', subtitle: '模型可调用的功能与外部扩展',
  draw: () => `<div class="layout even" id="abilities"></div>
    <div class="layout even">
      ${card('MCP 服务', '<div id="services"></div>', {name: 'Plug', side: button(icon('Plus') + '添加', 'service-new'), hint: '通过 Model Context Protocol 接入第三方工具'})}
      ${card('HTTP 接口', '<div id="endpoints"></div>', {name: 'Webhook', side: button(icon('Plus') + '添加', 'endpoint-new'), hint: '将 REST 接口注册为工具，适用于没有 MCP 服务的设备或系统'})}
    </div>
    ${card('调用记录', '<div id="recent"></div>', {name: 'ScrollText', hint: '最近 10 次工具调用，程序重启后清空'})}`,
  enter() { endpoints = mcp = toolInfo = null; this.load(); loadSources(); },
  async load() {
    const [a, b, c] = await Promise.allSettled([get('/api/endpoints'), get('/api/mcp'), get('/api/tools')]);
    if (a.value) endpoints = a.value.items;
    if (b.value) mcp = b.value; else mcp = {services: [], problem: b.reason?.message};
    if (c.value) toolInfo = c.value;
    if (current === 'tools') this.update();
  },
  /** Settings of a category that matter for what the assistant answers. */
  adjust(id) {
    const c = state.config, field = (label, control) => `<label class="field"><span>${label}</span>${control}</label>`;
    if (id === 'weather') return field('数据源', sourceSelect('weather')) + field('默认城市', `<select data-change="default-city">${options(c.cities.map(x => [x, x]), c.cities[0])}</select>`);
    if (id === 'quotes') return [['shares', '股票与基金'], ['rates', '外汇与贵金属'], ['coins', '加密货币']].map(([kind, label]) => field(label, sourceSelect(kind))).join('');
    if (id === 'music') return field('首选音源', `<select data-change="first-source">${options(c.music_sources.map(s => [s, sources[s][0]]), c.music_sources[0])}</select>`) + field('随后查找', `<span style="padding:8px 0">${c.music_sources.slice(1).map(s => sources[s][0]).join('、') || '无'}</span>`);
    return toggle('启用记忆', c.memory_enabled, 'data-change="memory-on"', c.memory_enabled ? `携带最近 ${c.memory_turns} 轮，其余通过检索获取` : '启用后才能检索');
  },
  update() {
    const c = state.config, tools = Object.fromEntries((toolInfo?.tools || []).map(t => [t.name, t]));
    const block = id => {
      const a = abilities[id], on = c.tools.includes(id);
      return `<section class="card"><header><span class="card-icon ${a.tone}">${icon(a.symbol)}</span><div class="grow"><h2>${a.name}</h2><p>${a.about}</p></div>${button('管理', 'go', `data-to="${a.page}"`, 'link')}
          <input type="checkbox" role="switch" data-change="ability" value="${id}" ${on ? 'checked' : ''} aria-label="允许模型使用${a.name}"></header>
        <ul class="functions ${on ? '' : 'disabled'}">${a.functions.map(([name, title, text]) => `<li><label><input type="checkbox" data-change="function" value="${name}" ${c.tools_off.includes(name) ? '' : 'checked'} ${on ? '' : 'disabled'}><span class="grow"><strong>${title}</strong><small>${text}</small></span>${tools[name]?.last ? `<time title="上次调用">${tools[name].last.at}${tools[name].last.ok ? '' : ' 失败'}</time>` : ''}</label></li>`).join('')}</ul>
        <div class="adjust">${this.adjust(id)}</div></section>`;
    };
    // Both columns are equally high in this order.
    put('#abilities', `<div class="stack">${block('weather')}${block('music')}</div><div class="stack">${block('quotes')}${block('memory')}</div>` + (state.tools_refused ? '<p class="note bad">当前对话模型不支持工具调用。固定指令仍然有效，复杂问题建议更换支持工具调用的模型。</p>' : ''));
    if (endpoints) put('#endpoints', endpoints.length ? `<ul class="rows">${endpoints.map((e, i) => `<li><span class="grow"><strong>${esc(e.name)}</strong><small>${e.trigger ? '触发词“' + esc(e.trigger.split(/[，,、;；]/)[0]) + '”' : '由模型判断何时调用'}${lastUse(toolInfo?.endpoints[e.id])}</small></span>
      ${button('测试', 'endpoint-run', `data-i="${i}"`)}${small('Pencil', '编辑', 'endpoint-edit', `data-i="${i}"`)}${small('Trash2', '删除', 'endpoint-delete', `data-i="${i}"`)}</li>`).join('')}</ul>`
      : empty('未添加。例如接入 Home Assistant 的传感器接口后，可直接询问室内温度。'));
    this.list();
    put('#recent', toolInfo?.recent.length ? `<ul class="rows">${toolInfo.recent.map(r => `<li><span class="grow">${esc(toolName(r.name))}</span><small>${r.at}</small><span class="badge ${r.ok ? 'on' : 'bad'}">${r.ok ? '成功' : '失败'}</span></li>`).join('')}</ul>` : empty('暂无记录。'));
  },
  list() {
    if (!mcp) return;
    if (mcp.problem) return put('#services', `<p class="note bad">${esc(mcp.problem)}</p>`);
    const used = mcp.services.flatMap(s => s.enabled ? s.tools.filter(t => t.on) : []);
    const cut = used.filter(t => !t.used).length;
    put('#services', (mcp.services.length ? `<ul class="rows">${mcp.services.map(s => {
      const on = s.tools.filter(t => t.on).length, open = openService === s.id;
      return `<li class="source"><span class="grow"><strong>${esc(s.name)}</strong><small class="${s.failed ? 'bad' : ''}">${esc(s.failed ? s.status : `${s.place}${s.tools.length ? ` · 已启用 ${on} / ${s.tools.length} 个工具` : ''}${s.last ? ' · ' + s.last : ''}`)}</small></span>
        <span class="source-tools">${button(open ? '收起' : '工具', 'service-open', `data-id="${esc(s.id)}"`)}${small('RefreshCw', '重新读取工具', 'service-load', `data-id="${esc(s.id)}"`)}${s.program ? '' : small('Pencil', '编辑', 'service-edit', `data-id="${esc(s.id)}"`)}${small('Trash2', '删除', 'service-delete', `data-id="${esc(s.id)}"`)}</span>
        <input type="checkbox" role="switch" data-change="service-on" value="${esc(s.id)}" ${s.enabled ? 'checked' : ''} aria-label="启用${esc(s.name)}">
        ${open ? `<div class="tool-list">${s.tools.map(t => `<label><input type="checkbox" data-change="tool-on" data-id="${esc(s.id)}" value="${esc(t.name)}" ${t.on ? 'checked' : ''}><span><strong>${esc(t.name)}</strong>${t.changes ? '<span class="badge bad">会修改数据</span>' : t.read_only ? '<span class="badge">只读</span>' : ''}<small>${esc(t.description)}</small></span></label>`).join('') || empty('该服务没有提供工具。')}</div>` : ''}</li>`;
    }).join('')}</ul>` : empty('未添加。支持服务地址、启动命令，以及服务商提供的 JSON 配置。')) +
      (cut ? `<p class="note bad">启用的工具超出上限，有 ${cut} 个未提供给模型。请停用不需要的工具，最多 ${mcp.limit} 个。</p>` : ''));
  },
};
const lastUse = last => last ? ` · 上次 ${last.at}${last.ok ? '' : ' 失败'}` : '';
function toolName(name) {
  const plain = name.replace(/^paper_/, ''), known = {music_status: '查询播放状态', music_control: '控制音乐', weather: '查询天气', quote: '查询行情', quote_history: '查询走势', memory_find: '记忆检索'};
  if (known[plain]) return known[plain];
  return name.startsWith('mcp_') ? name.slice(4).replace(/_[0-9a-f]{8}$/, '') : plain.startsWith('lookup_') ? 'HTTP 接口' : plain;
}

// ----------------------------------------------------------- own addresses

const places = text => [...new Set([...String(text).matchAll(/\{\{\s*([A-Za-z_]\w{0,31})\s*(?::([^{}]*))?\}\}/g)].map(m => m[1]))];

function endpointForm(e) {
  trying = {item: e, result: undefined};
  const blanks = places(e.url + e.body);
  openDialog(e.id ? '编辑 HTTP 接口' : '添加 HTTP 接口', `<form class="stack" data-submit="endpoint-save" data-input="endpoint-typed">
    <label class="field"><span>名称</span><input name="name" value="${esc(e.name)}" maxlength="80" required placeholder="例如：客厅温度"></label>
    <div class="line top-align"><label class="field"><span>方法</span><select name="method">${options([['GET', 'GET'], ['POST', 'POST']], e.method || 'GET')}</select></label>
      <label class="field grow"><span>接口地址</span><input name="url" value="${esc(e.url)}" required spellcheck="false" placeholder="http://192.168.1.20:8123/api/states/sensor.t"></label></div>
    <label class="field" id="body-field" ${e.method === 'POST' ? '' : 'hidden'}><span>请求体（JSON）</span><textarea name="body" rows="3" spellcheck="false" placeholder='{"entity_id": "light.living_room"}'>${esc(e.body)}</textarea></label>
    <p class="note">可变参数写作 <code>{{city:城市名}}</code>，由模型根据提问填写；<code>{{query}}</code> 代表完整提问。</p>
    <details ${e.header || e.secret_set ? 'open' : ''}><summary>身份验证</summary><div class="line top-align"><label class="field"><span>请求头</span><input name="header" value="${esc(e.header)}" placeholder="Authorization" spellcheck="false"></label>
      <label class="field grow"><span>密钥</span><input name="secret" type="password" placeholder="${e.secret_set ? '已保存，留空则不变' : ''}" autocomplete="off"></label></div></details>
    <div id="try-values">${blanks.filter(b => b !== 'query').map(b => tryField(b)).join('')}</div>
    <div class="line">${button(icon('Play') + '发送请求', 'endpoint-try')}<span class="note">查看返回数据，并点选需要播报的字段</span></div>
    <div id="try-result"></div>
    <input type="hidden" name="path" value="${esc(e.path)}">
    <label class="field"><span>播报模板</span><input name="template" value="${esc(e.template)}" placeholder="{name}是 {value}" maxlength="500"><small><code>{value}</code> 代表所选字段的值。未选择字段时，由模型概括返回内容。</small></label>
    <label class="field"><span>触发词（可选）</span><input name="trigger" value="${esc(e.trigger)}" placeholder="屋里多少度、室温" maxlength="200"><small>命中后直接查询，不经过模型。多个以顿号分隔。</small></label>
    <label class="field"><span>功能说明（可选）</span><input name="description" value="${esc(e.description)}" maxlength="300" placeholder="供模型判断何时调用，例如：查询客厅温湿度"></label>
    <footer class="line"><span class="grow"></span><button class="primary">保存</button></footer></form>`);
  drawTry();
}
const tryField = name => `<label class="field"><span>测试参数 ${esc(name)}</span><input data-try="${esc(name)}"></label>`;
function readForm() {
  const f = $('#dialog form').elements, e = trying.item;
  const item = {id: e.id || '', model_enabled: true};
  for (const name of ['name', 'method', 'url', 'body', 'path', 'template', 'trigger', 'description', 'header', 'secret']) item[name] = f[name].value.trim();
  return item;
}
/** The answer as a tree in which a value can be clicked. */
function tree(value, path, chosen, second = null) {
  if (value === null || typeof value !== 'object') {
    const text = String(value), id = path.join('.');
    return `<button type="button" class="leaf ${id === chosen ? 'chosen' : id === second ? 'second' : ''}" data-act="endpoint-pick" data-path="${esc(id)}">${esc(text.length > 120 ? text.slice(0, 120) + '…' : text)}</button>`;
  }
  const entries = Object.entries(value).slice(0, 60);
  return `<ul>${entries.map(([k, v]) => `<li><span class="name">${esc(Array.isArray(value) ? `第 ${+k + 1} 项` : k)}</span> ${tree(v, [...path, k], chosen, second)}</li>`).join('')}${Object.keys(value).length > 60 ? '<li>…</li>' : ''}</ul>`;
}
function drawTry() {
  const el = $('#try-result');
  if (!el) return;
  const path = $('#dialog form').elements.path.value;
  if (trying.result === undefined) { el.innerHTML = path ? `<p class="note">当前字段：<code>${esc(path)}</code></p>` : ''; return; }
  el.innerHTML = `<div class="answer">${tree(trying.result, [], path)}</div>${trying.sentence != null ? `<p class="note">播报内容：<strong>${esc(trying.sentence)}</strong></p>` : `<p class="note">${path ? '' : '未选择字段，由模型读取完整结果后回答。'}</p>`}
    ${path ? button('清除字段', 'endpoint-pick', 'data-path=""') : ''}`;
}
async function tryEndpoint(item, given) {
  const answer = await post('/api/endpoints/test', {item, text: given.query || '测试', arguments: given});
  trying.result = answer.result;
  trying.sentence = answer.sentence;
}

Object.assign(acts, {
  ability(el) {
    const on = state.config.tools;
    return save({tools: el.checked ? [...on, el.value] : on.filter(t => t !== el.value)}, el.checked ? '已启用' : '已停用');
  },
  function(el) {
    const off = state.config.tools_off;
    return save({tools_off: el.checked ? off.filter(t => t !== el.value) : [...off, el.value]}, el.checked ? '已启用' : '已停用');
  },
  'first-source': el => save({music_sources: [el.value, ...state.config.music_sources.filter(s => s !== el.value)]}, '已更改首选音源'),
  'default-city': el => save({cities: [el.value, ...state.config.cities.filter(c => c !== el.value)]}, '已更改默认城市'),
  'endpoint-new': () => endpointForm({name: '', url: '', method: 'GET', body: '', path: '', template: '', trigger: '', description: '', header: ''}),
  'endpoint-edit': el => endpointForm(endpoints[+el.dataset.i]),
  'endpoint-typed'(form, event) {
    const f = form.elements;
    $('#body-field').hidden = f.method.value !== 'POST';
    if (!['url', 'body', 'method'].includes(event.target.name)) return;
    const known = Object.fromEntries($$('[data-try]').map(i => [i.dataset.try, i.value]));
    $('#try-values').innerHTML = places(f.url.value + (f.method.value === 'POST' ? f.body.value : '')).filter(b => b !== 'query').map(tryField).join('');
    for (const i of $$('[data-try]')) i.value = known[i.dataset.try] || '';
  },
  'endpoint-try': el => busy(el, async () => {
    await tryEndpoint(readForm(), Object.fromEntries($$('[data-try]').map(i => [i.dataset.try, i.value])));
    drawTry();
  }, '查询中…'),
  async 'endpoint-pick'(el) {
    const f = $('#dialog form').elements;
    f.path.value = el.dataset.path;
    if (f.path.value && !f.template.value) f.template.value = '{name}是 {value}';
    let value = trying.result;
    for (const part of f.path.value ? f.path.value.split('.') : []) value = value?.[part];
    trying.sentence = value !== null && typeof value !== 'object' ? (f.template.value || '{value}').replaceAll('{name}', f.name.value).replaceAll('{value}', value) : null;
    drawTry();
  },
  'endpoint-save': form => busy($('.primary', form), async () => {
    endpoints = (await post('/api/endpoints', {operation: 'save', item: readForm()})).items;
    closeDialog(); pages.tools.update(); toast('已保存');
  }),
  'endpoint-run': el => busy(el, async () => {
    const e = endpoints[+el.dataset.i], blanks = places(e.url + e.body).filter(b => b !== 'query'), given = {};
    for (const b of blanks) { given[b] = prompt(`测试参数 ${b}：`); if (given[b] === null) return; }
    trying = {item: e};
    await tryEndpoint(e, given);
    openDialog(e.name, `<div class="answer">${tree(trying.result, [], e.path)}</div>${trying.sentence != null ? `<p>播报内容：<strong>${esc(trying.sentence)}</strong></p>` : '<p class="note">由模型读取结果后回答。</p>'}`);
    for (const leaf of $$('#dialog .leaf')) leaf.disabled = true;
  }, '查询中…'),
  'endpoint-delete': async el => {
    const e = endpoints[+el.dataset.i];
    if (confirm(`删除接口“${e.name}”？`)) { endpoints = (await post('/api/endpoints', {operation: 'delete', id: e.id})).items; pages.tools.update(); }
  },
  'service-new': () => openDialog('添加 MCP 服务', `<form class="stack" data-submit="service-add"><label class="field"><span>服务地址、启动命令或 JSON 配置</span>
    <textarea name="text" rows="6" required spellcheck="false" placeholder="粘贴服务商提供的内容，例如：&#10;https://mcp.example.com/mcp?key=…&#10;npx -y @modelcontextprotocol/server-everything&#10;{&quot;mcpServers&quot;: { … }}"></textarea></label>
    <div class="columns"><label class="field"><span>名称（可选）</span><input name="name" maxlength="48"></label><label class="field"><span>密钥（可选）</span><input name="key" type="password" autocomplete="off"></label></div>
    <div class="chips"><span class="note">免密钥示例</span>${[['DeepWiki', 'https://mcp.deepwiki.com/mcp'], ['Microsoft Learn', 'https://learn.microsoft.com/api/mcp']].map(([name, url]) => button(name, 'service-example', `data-name="${name}" data-url="${url}"`)).join('')}</div>
    <p class="note">启动命令会在本机运行第三方程序，请仅添加可信来源。${isLocal ? '' : '从其他设备访问时只能添加服务地址。'}</p>
    <footer class="line"><span class="grow"></span><button class="primary">添加</button></footer></form>`),
  'service-example': el => { const f = $('#dialog form').elements; f.text.value = el.dataset.url; f.name.value = el.dataset.name; },
  'service-add': form => busy($('.primary', form), async () => {
    const f = form.elements, before = new Set(mcp.services?.map(s => s.id));
    mcp = await post('/api/mcp', {operation: 'add', text: f.text.value, name: f.name.value, key: f.key.value});
    closeDialog();
    const added = mcp.services.filter(s => !before.has(s.id));
    openService = added[0]?.id || '';
    pages.tools.list();
    const failed = added.find(s => s.failed);
    toast(failed ? `已添加，但还不能用：${failed.status}` : `已添加，可以使用 ${added.reduce((n, s) => n + s.tools.length, 0)} 个工具`, !!failed);
  }, '正在连接并读取工具…'),
  'service-open': el => { openService = openService === el.dataset.id ? '' : el.dataset.id; pages.tools.list(); },
  'service-load': el => busy(el, async () => { mcp = await post('/api/mcp', {operation: 'load', id: el.dataset.id}); pages.tools.list(); const s = mcp.services.find(s => s.id === el.dataset.id); toast(s?.status || '', s?.failed); }, '读取中…'),
  'service-edit'(el) {
    const s = mcp.services.find(s => s.id === el.dataset.id);
    openDialog('编辑 MCP 服务', `<form class="stack" data-submit="service-save" data-id="${esc(s.id)}"><label class="field"><span>名称</span><input name="name" value="${esc(s.name)}" maxlength="48" required></label>
      <label class="field"><span>服务地址</span><input name="url" placeholder="${esc(s.place)}（留空则不变）" spellcheck="false"></label>
      <label class="field"><span>密钥</span><input name="key" type="password" placeholder="${s.keys?.length ? '已保存，留空则不变' : ''}" autocomplete="off"></label>
      ${s.keys?.length ? '<label class="check"><input type="checkbox" name="clear">删除已保存的密钥</label>' : ''}<footer class="line"><span class="grow"></span><button class="primary">保存</button></footer></form>`);
  },
  'service-save': form => busy($('.primary', form), async () => {
    const f = form.elements;
    mcp = await post('/api/mcp', {operation: 'edit', id: form.dataset.id, name: f.name.value, url: f.url.value, key: f.key.value, clear_key: !!f.clear?.checked});
    closeDialog(); pages.tools.list(); toast('已保存');
  }, '正在连接…'),
  'service-on': async el => { mcp = await post('/api/mcp', {operation: 'enable', id: el.value, on: el.checked}); pages.tools.list(); },
  'tool-on': async el => { mcp = await post('/api/mcp', {operation: 'allow', id: el.dataset.id, tool: el.value, on: el.checked}); pages.tools.list(); },
  'service-delete': async el => {
    const s = mcp.services.find(s => s.id === el.dataset.id);
    if (confirm(`删除服务“${s.name}”？`)) { mcp = await post('/api/mcp', {operation: 'delete', id: s.id}); pages.tools.list(); }
  },
});
