'use strict';
// The services that weather and prices come from. Several pages show them.

const sourceFields = {weather: 'weather_source', shares: 'share_source', rates: 'rate_source', coins: 'coin_source'};
let sourceGroups = null, openSource = '';

async function loadSources() {
  try { sourceGroups = (await get('/api/sources')).groups; drawPage(); } catch (error) { toast(error.message, true); }
}
const sourceGroup = kind => sourceGroups?.find(g => g.kind === kind);

/** How a service answered the last time. */
function sourceState(s) {
  if (!s.ready) return '<span class="state">未配置</span>';
  if (s.problem == null) return '<span class="state">未检测</span>';
  return s.problem ? `<span class="state bad"><span class="dot off"></span>${esc(s.problem)}</span>`
    : `<span class="state"><span class="dot on"></span>正常 · ${s.milliseconds} ms</span>`;
}
/** Choose the preferred service of a kind. */
function sourceSelect(kind) {
  const group = sourceGroup(kind), chosen = state.config[sourceFields[kind]];
  const usable = (group?.sources || []).filter(s => s.ready || s.id === chosen).map(s => [s.id, s.name]);
  return `<select data-change="source-choose" data-kind="${kind}" aria-label="${group?.name || ''}数据源">${options(usable, chosen)}</select>`;
}
/** The service that answers at the moment, if it is not the preferred one. */
function sourceStandIn(kind) {
  const group = sourceGroup(kind), used = group?.sources.find(s => s.id === group.used);
  return used && group.used !== group.chosen ? `<p class="note bad">首选数据源暂时不可用，正在使用${esc(used.name)}。</p>` : '';
}
const sourceTest = kinds => button(icon('Activity') + '检测', 'source-test', `data-kinds="${kinds}"`);

/** All services of a kind with everything that can be set. */
function sourceList(kind) {
  const group = sourceGroup(kind), chosen = state.config[sourceFields[kind]];
  if (!group) return waiting;
  const row = s => `<li class="${s.id === chosen ? 'chosen' : ''}"><label>
      <input type="radio" name="source-${kind}" value="${s.id}" data-change="source-choose" data-kind="${kind}"
        ${s.id === chosen ? 'checked' : ''} ${s.ready ? '' : 'disabled'}>
      <span><strong>${esc(s.name)}</strong> ${s.key ? '' : '<span class="badge">免密钥</span>'}<small>${esc(s.about)}</small></span>
      ${sourceState(s)}</label>${!s.key ? '' : openSource === s.id ? sourceForm(s)
    : button(s.key_set ? '更改密钥' : '配置密钥', 'source-open', `data-id="${s.id}"`, 'link')}</li>`;
  return `<ul class="services">${group.sources.map(row).join('')}</ul>`;
}
function sourceForm(s) {
  const host = `<label class="field"><span>API Host</span>
    <input name="host" value="${esc(s.host)}" placeholder="abcxyz.qweatherapi.com" spellcheck="false" required></label>`;
  return `<form class="flow" data-submit="source-save" data-id="${s.id}">${s.needs_host ? host : ''}
    <label class="field"><span>${esc(s.key)}</span><input name="key" type="password" autocomplete="off"
      placeholder="${s.key_set ? '已保存，留空则不变' : ''}" ${s.key_set ? '' : 'required'}></label>
    <p class="note">${s.needs_host ? '两项都在控制台“设置”和“项目”中查看。' : ''}密钥只保存在本机，保存前会先验证。
      <a href="${esc(s.site)}" target="_blank" rel="noopener">获取密钥</a></p>
    <div class="line"><button class="primary">验证并保存</button>${button('取消', 'source-open')}<span class="grow"></span>
      ${s.key_set ? button('删除密钥', 'source-delete', `data-id="${s.id}"`) : ''}</div></form>`;
}
/** Close the form, and show what the program says about the services now. */
function sourcesChanged({groups}) {
  sourceGroups = groups;
  openSource = '';
  document.activeElement.blur();
  drawPage();
}

Object.assign(acts, {
  'source-choose': async el => {
    if (await save({[sourceFields[el.dataset.kind]]: el.value}, '已切换数据源')) setTimeout(loadSources, 2500);
  },
  'source-test': el => busy(el, async () => {
    const kinds = el.dataset.kinds.split(' ');
    for (const kind of kinds) { sourceGroups = (await post('/api/sources', {operation: 'test', kind})).groups; drawPage(); }
    const bad = kinds.flatMap(k => sourceGroup(k).sources).filter(s => s.problem).length;
    toast(bad ? `${bad} 个数据源没有响应` : '全部数据源正常', bad > 0);
  }, '检测中…'),
  'source-open'(el) {
    openSource = el.dataset.id || '';
    document.activeElement.blur();
    drawPage();
    $('[data-submit=source-save] input')?.focus();
  },
  'source-save': form => busy($('.primary', form), async () => {
    const {key, host} = form.elements;
    const answer = await post('/api/sources', {operation: 'save', id: form.dataset.id, key: key.value.trim(), host: host?.value.trim() || ''});
    sourcesChanged(answer);
    toast('已保存。' + answer.message);
  }, '正在验证…'),
  async 'source-delete'(el) {
    if (confirm('删除这个数据源的密钥？')) sourcesChanged(await post('/api/sources', {operation: 'delete', id: el.dataset.id}));
  },
});
