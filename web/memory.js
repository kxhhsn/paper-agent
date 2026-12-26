'use strict';
// What the assistant remembers: facts the user confirmed, and what was said.

let memory = null, memoryWords = '', memoryTalk = false, memoryTimer;
/** How much of the last conversations goes along with a question: turns, and
 *  characters together with the facts. */
const memorySizes = [['较少', 5, 4000], ['适中', 20, 12000], ['较多', 100, 48000]];

/** Mark what a text shares with the question. */
function highlight(text, words) {
  const parts = words.toLowerCase().match(/[a-z0-9]+|[\u3400-\u9fff]/g) || [], lower = text.toLowerCase();
  const hit = new Array(text.length).fill(false), latin = part => /[a-z0-9]/.test(part || 'a');
  const mark = part => { for (let at = lower.indexOf(part); at >= 0; at = lower.indexOf(part, at + 1)) hit.fill(true, at, at + part.length); };
  parts.forEach((part, i) => { if (latin(part)) mark(part); else if (!latin(parts[i + 1])) mark(part + parts[i + 1]); });
  // Found by its meaning: show at least the characters both have.
  if (!hit.includes(true)) for (const part of parts) if (!/[的了我你在是说过什么哪]/.test(part)) mark(part);
  let out = '';
  for (let i = 0; i < text.length; i++) {
    out += (hit[i] && !hit[i - 1] ? '<mark>' : '') + esc(text[i]) + (hit[i] && !hit[i + 1] ? '</mark>' : '');
  }
  return out;
}

pages.memory = {
  title: '记忆', subtitle: '长期记忆与对话记录',
  draw: () => layout(
    card('对话记录', `<form class="line" data-submit="memory-search" data-input="memory-typed">
        <input name="q" placeholder="按内容或时间检索，例如：停车位置、昨天、上周说的快递" maxlength="100" autocomplete="off">
        <button>${icon('Search')}检索</button></form><div id="turns"></div>`,
    {name: 'History', hint: '<span id="turns-count"></span>', side: '<span id="turns-clear"></span>'}),
    card('记忆设置', '<div id="memory-settings" class="settings"></div>', {name: 'BrainCircuit', hint: '数据仅保存在本机'}) +
    card('长期记忆', '<div id="facts"></div>', {name: 'BookMarked', hint: '每次对话都会提供给模型的事实'})),
  enter() { memory = null; memoryWords = ''; this.load(); },
  async load(from = 0) {
    const words = memoryWords;
    try {
      const page = await get(`/api/memory?q=${encodeURIComponent(words)}&from=${from}`);
      if (words !== memoryWords) return;
      const facts = words && memory ? memory.facts : page.facts;
      memory = {...page, facts, matched: words ? page.facts : [], turns: from && memory ? memory.turns.concat(page.turns) : page.turns};
      if (current === 'memory') drawPage();
    } catch (error) { toast(error.message, true); }
  },
  update() {
    if (current !== 'memory' || !state) return;
    // A conversation has just ended.
    if (memoryTalk && !state.talk && !memoryWords) setTimeout(() => this.load(), 300);
    memoryTalk = !!state.talk;
    this.settings();
    const m = memory;
    if (!m) return put('#turns', waiting);
    const fact = (f, i) => `<li><input class="bare" value="${esc(f)}" maxlength="1000" data-change="fact-edit" data-i="${i}" aria-label="长期记忆">
      ${small('Trash2', '删除', 'fact-delete', `data-i="${i}"`)}</li>`;
    put('#facts', (m.facts.length ? `<ul class="rows">${m.facts.map(fact).join('')}</ul>` : empty('暂无内容。对助手说“记住我喜欢喝茶”即可添加。')) +
      `<form class="line" data-submit="fact-add"><input name="fact" placeholder="添加一条，例如：我住在杭州" maxlength="500" autocomplete="off">
        <button>${icon('Plus')}添加</button></form>`);
    put('#turns-count', memoryWords ? `找到 ${m.found} 条` : `共 ${m.total} 轮，最多保留 ${m.limit} 轮`);
    put('#turns-clear', m.total ? button('清空', 'turns-clear') : '');
    const mark = text => highlight(text, memoryWords), more = memoryWords ? 0 : m.total - m.turns.length;
    const turn = (t, i) => `<div class="turn"><div class="grow"><small>${esc(t.time || '更早')}</small><p class="you">${mark(t.transcript)}</p>
      <p>${mark(t.reply)}</p></div>${small('Trash2', '删除这轮对话', 'turn-delete', `data-i="${i}"`)}</div>`;
    put('#turns', !state.config.memory_enabled && !m.total ? empty('记忆未启用，对话不会被保存。') :
      (m.matched.length ? `<h3>相关的长期记忆</h3><ul>${m.matched.map(f => `<li>${mark(f)}</li>`).join('')}</ul>` : '') +
      (m.turns.length ? `<div class="turns">${m.turns.map(turn).join('')}</div>` : empty(memoryWords ? '没有相关的对话。' : '暂无对话记录。')) +
      (more > 0 ? button(`加载更多（剩余 ${more} 轮）`, 'turns-more') : ''));
  },
  settings() {
    const c = state.config, sizes = memorySizes.map(([name, turns, chars]) => [`${turns} ${chars}`, `${name}（${turns} 轮以内）`]);
    const size = `${c.memory_turns} ${c.memory_chars}`;
    // Older settings had two numbers of their own.
    if (!sizes.some(([id]) => id === size)) sizes.push([size, `自定义（${c.memory_turns} 轮以内）`]);
    put('#memory-settings', toggle('启用记忆', c.memory_enabled, 'data-change="memory-on"', '使用在线模型时，相关内容会随问题发送给该服务') +
      setting('随问题携带的对话', `<select data-change="memory-size" aria-label="随问题携带的对话">${options(sizes, size)}</select>`,
        '更早的内容通过检索获取。携带越多，回答越慢、费用越高'));
  },
};
/** Change what is remembered, and read it again. */
const changeMemory = (operation, more) => post('/api/memory', {operation, ...more}).then(() => pages.memory.load());
Object.assign(acts, {
  'memory-search': form => { clearTimeout(memoryTimer); memoryWords = form.elements.q.value.trim(); return pages.memory.load(); },
  'memory-typed': form => { clearTimeout(memoryTimer); memoryTimer = setTimeout(() => acts['memory-search'](form), 350); },
  'memory-on': async el => { if (await save({memory_enabled: el.checked}, el.checked ? '已启用记忆' : '已停用记忆')) pages.memory.load(); },
  'memory-size': el => { const [turns, chars] = el.value.split(' ').map(Number); return save({memory_turns: turns, memory_chars: chars}); },
  number: el => save({[el.dataset.name]: +el.value}),
  'turns-more': () => pages.memory.load(memory.turns.length),
  'turns-clear': () => { if (confirm('清空全部对话记录？长期记忆会保留。')) return changeMemory('clear_turns'); },
  'turn-delete': el => { const {transcript, at} = memory.turns[+el.dataset.i]; return changeMemory('delete_turn', {transcript, at}); },
  async 'fact-add'(form) {
    const fact = form.elements.fact.value.trim();
    if (!fact) return;
    form.reset(); document.activeElement.blur();
    return changeMemory('add_fact', {fact});
  },
  async 'fact-edit'(el) {
    const fact = memory.facts[+el.dataset.i], replacement = el.value.trim();
    if (!replacement || replacement === fact) return pages.memory.load();
    await changeMemory('edit_fact', {fact, replacement});
    toast('已保存');
  },
  'fact-delete': el => changeMemory('delete_fact', {fact: memory.facts[+el.dataset.i]}),
});
