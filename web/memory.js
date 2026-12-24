'use strict';
// What the assistant remembers: facts the user confirmed, and what was said.

let memory = null, memoryWords = '', memoryTalk = false;

/** Mark what a text shares with the question. */
function highlight(text, words) {
  const parts = words.toLowerCase().match(/[a-z0-9]+|[\u3400-\u9fff]/g) || [], lower = text.toLowerCase(), hit = new Array(text.length).fill(false);
  const mark = part => { for (let at = lower.indexOf(part); at >= 0; at = lower.indexOf(part, at + 1)) hit.fill(true, at, at + part.length); };
  parts.forEach((part, i) => { if (/[a-z0-9]/.test(part)) mark(part); else if (parts[i + 1] && !/[a-z0-9]/.test(parts[i + 1])) mark(part + parts[i + 1]); });
  // Found by its meaning: show at least the characters both have.
  if (!hit.includes(true)) for (const part of parts) if (!/[的了我你在是说过什么哪]/.test(part)) mark(part);
  let out = '';
  for (let i = 0; i < text.length; i++) out += (hit[i] && !hit[i - 1] ? '<mark>' : '') + esc(text[i]) + (hit[i] && !hit[i + 1] ? '</mark>' : '');
  return out;
}

pages.memory = {
  title: '记忆', subtitle: '长期记忆与对话记录',
  draw: () => layout(
    card('对话记录', `<form class="line" data-submit="memory-search" data-input="memory-typed"><input name="q" placeholder="按内容或时间检索，例如：停车位置、昨天、上周说的快递" maxlength="100" autocomplete="off"><button>${icon('Search')}检索</button></form><div id="turns"></div>`,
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
      this.update();
    } catch (error) { toast(error.message, true); }
  },
  update() {
    if (current !== 'memory' || !state) return;
    // A conversation has just ended.
    if (memoryTalk && !state.talk && !memoryWords) setTimeout(() => this.load(), 300);
    memoryTalk = !!state.talk;
    const c = state.config, m = memory;
    put('#memory-settings', toggle('启用记忆', c.memory_enabled, 'data-change="memory-on"', '使用在线模型时，相关内容会随问题发送给该服务') +
      setting('携带最近对话', `<select data-change="number" data-name="memory_turns" aria-label="携带最近对话">${options([5, 10, 20, 40, 100].concat([5, 10, 20, 40, 100].includes(c.memory_turns) ? [] : [c.memory_turns]).sort((a, b) => a - b).map(n => [String(n), n + ' 轮']), String(c.memory_turns))}</select>`, '更早的内容通过检索获取') +
      setting('上下文上限', `<select data-change="number" data-name="memory_chars" aria-label="上下文上限">${options([4000, 8000, 12000, 24000, 48000].concat([4000, 8000, 12000, 24000, 48000].includes(c.memory_chars) ? [] : [c.memory_chars]).sort((a, b) => a - b).map(n => [String(n), n + ' 字']), String(c.memory_chars))}</select>`, '包含长期记忆与最近对话'));
    if (!m) return put('#turns', spinner);
    put('#facts', (m.facts.length ? `<ul class="rows">${m.facts.map((f, i) => `<li><input class="bare" value="${esc(f)}" maxlength="1000" data-change="fact-edit" data-i="${i}" aria-label="长期记忆"><span class="row-buttons">${small('Trash2', '删除', 'fact-delete', `data-i="${i}"`)}</span></li>`).join('')}</ul>` : empty('暂无内容。对助手说“记住我喜欢喝茶”即可添加。')) +
      `<form class="line" data-submit="fact-add"><input name="fact" placeholder="添加一条，例如：我住在杭州" maxlength="500" autocomplete="off"><button>${icon('Plus')}添加</button></form>`);
    put('#turns-count', memoryWords ? `找到 ${m.found} 条` : `共 ${m.total} 轮，最多保留 ${m.limit} 轮`);
    put('#turns-clear', m.total ? button('清空', 'turns-clear') : '');
    const turn = (t, i) => `<div class="turn"><div class="grow"><small>${esc(t.time || '更早')}</small><p class="you">${highlight(t.transcript, memoryWords)}</p><p>${highlight(t.reply, memoryWords)}</p></div>${small('Trash2', '删除这轮对话', 'turn-delete', `data-i="${i}"`)}</div>`;
    put('#turns', !c.memory_enabled && !m.total ? empty(`记忆未启用，对话不会被保存。`) :
      (m.matched.length ? `<h3>相关的长期记忆</h3><ul>${m.matched.map(f => `<li>${highlight(f, memoryWords)}</li>`).join('')}</ul>` : '') +
      (m.turns.length ? `<div class="turns">${m.turns.map(turn).join('')}</div>` : empty(memoryWords ? '没有相关的对话。' : '暂无对话记录。')) +
      (!memoryWords && m.turns.length < m.total ? button(`加载更多（剩余 ${m.total - m.turns.length} 轮）`, 'turns-more') : ''));
  },
};
let memoryTimer;
Object.assign(acts, {
  'memory-search': form => { clearTimeout(memoryTimer); memoryWords = form.elements.q.value.trim(); return pages.memory.load(); },
  'memory-typed'(form) { clearTimeout(memoryTimer); memoryTimer = setTimeout(() => acts['memory-search'](form), 350); },
  'memory-on': async el => { if (await save({memory_enabled: el.checked}, el.checked ? '已启用记忆' : '已停用记忆')) { if (current === 'memory') pages.memory.load(); } },
  number: el => save({[el.dataset.name]: +el.value}),
  'turns-more': () => pages.memory.load(memory.turns.length),
  'turns-clear': async () => { if (confirm('清空全部对话记录？长期记忆会保留。')) { await post('/api/memory', {operation: 'clear_turns'}); pages.memory.load(); } },
  'turn-delete': async el => { const t = memory.turns[+el.dataset.i]; await post('/api/memory', {operation: 'delete_turn', transcript: t.transcript, at: t.at}); pages.memory.load(); },
  'fact-add': async form => { const fact = form.elements.fact.value.trim(); if (fact) { await post('/api/memory', {operation: 'add_fact', fact}); form.reset(); document.activeElement.blur(); pages.memory.load(); } },
  'fact-edit': async el => { const fact = memory.facts[+el.dataset.i], replacement = el.value.trim(); if (replacement && replacement !== fact) { await post('/api/memory', {operation: 'edit_fact', fact, replacement}); toast('已保存'); } pages.memory.load(); },
  'fact-delete': async el => { await post('/api/memory', {operation: 'delete_fact', fact: memory.facts[+el.dataset.i]}); pages.memory.load(); },
});
