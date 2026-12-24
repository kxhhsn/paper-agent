'use strict';
// The services that answer, listen and speak, and how they should do it. The
// services are the only settings with a button for saving, because address,
// key and model belong together.

// Missing capability = no compatible preset. An empty chat model means that
// the service expects a name of its own or a choice from the list.
const providers = [
  {id: 'mimo', name: '小米 MiMo', url: 'https://api.xiaomimimo.com/v1', chat: 'mimo-v2.6-flash', asr: 'mimo-v2.5-asr', tts: 'mimo-v2.5-tts', voice: 'mimo_default', hint: '使用小米 MiMo 开放平台的按量计费 API 密钥。'},
  {id: 'deepseek', name: 'DeepSeek', url: 'https://api.deepseek.com', chat: 'deepseek-flash'},
  {id: 'qwen', name: '阿里云百炼 · 通义千问', url: 'https://dashscope.aliyuncs.com/compatible-mode/v1', chat: 'qwen-plus', hint: '默认为北京地域，其他地域请选择“自定义”。'},
  {id: 'glm', name: '智谱 GLM', url: 'https://open.bigmodel.cn/api/paas/v4', chat: 'glm-4.7'},
  {id: 'kimi', name: '月之暗面 Kimi', url: 'https://api.moonshot.cn/v1', chat: 'kimi-k3.1-pro'},
  {id: 'doubao', name: '火山方舟 · 豆包', url: 'https://ark.cn-beijing.volces.com/api/v3', chat: '', hint: '填写已开通的模型 ID，或自己的 ep- 推理接入点。'},
  {id: 'minimax', name: 'MiniMax', url: 'https://api.minimax.cn/v1', chat: 'MiniMax-M4'},
  {id: 'siliconflow', name: '硅基流动', url: 'https://api.siliconflow.cn/v1', chat: '', asr: 'FunAudioLLM/SenseVoiceSmall', tts: 'FunAudioLLM/CosyVoice2-0.5B', voice: 'FunAudioLLM/CosyVoice2-0.5B:alex'},
  {id: 'hunyuan', name: '腾讯混元', url: 'https://api.hunyuan.cloud.tencent.com/v1', chat: 'hunyuan-turbos-latest'},
  {id: 'qianfan', name: '百度智能云千帆', url: 'https://qianfan.baidubce.com/v2', chat: ''},
  {id: 'spark', name: '讯飞星火', url: 'https://spark-api-open.xf-yun.com/v1', chat: 'generalv3.5', hint: '密钥填写讯飞 HTTP 服务的 APIPassword。'},
  {id: 'step', name: '阶跃星辰', url: 'https://api.stepfun.com/v1', chat: ''},
  {id: 'modelscope', name: '魔搭 ModelScope', url: 'https://api-inference.modelscope.cn/v1', chat: ''},
  {id: 'openai', name: 'OpenAI', url: 'https://api.openai.com/v1', chat: 'gpt-4o-mini', asr: 'whisper-1', tts: 'tts-1', voice: 'alloy'},
  {id: 'gemini', name: 'Google Gemini', url: 'https://generativelanguage.googleapis.com/v1beta/openai', chat: ''},
  {id: 'claude', name: 'Anthropic Claude', url: 'https://api.anthropic.com/v1', chat: '', hint: '使用 OpenAI 兼容模式。读不到模型列表时，请直接填写模型 ID。'},
  {id: 'xai', name: 'xAI Grok', url: 'https://api.x.ai/v1', chat: ''},
  {id: 'mistral', name: 'Mistral AI', url: 'https://api.mistral.ai/v1', chat: 'mistral-large-latest'},
  {id: 'groq', name: 'Groq', url: 'https://api.groq.com/openai/v1', chat: 'openai/gpt-oss-20b', asr: 'whisper-large-v3'},
  {id: 'router', name: 'OpenRouter', url: 'https://openrouter.ai/api/v1', chat: ''},
  {id: 'together', name: 'Together AI', url: 'https://api.together.ai/v1', chat: ''},
  {id: 'nvidia', name: 'NVIDIA NIM', url: 'https://integrate.api.nvidia.com/v1', chat: ''},
  {id: 'fireworks', name: 'Fireworks AI', url: 'https://api.fireworks.ai/inference/v1', chat: ''},
  {id: 'perplexity', name: 'Perplexity Sonar', url: 'https://api.perplexity.ai', chat: 'sonar'},
  {id: 'cohere', name: 'Cohere', url: 'https://api.cohere.ai/compatibility/v1', chat: 'command-a-plus-05-2026'},
  {id: 'cerebras', name: 'Cerebras', url: 'https://api.cerebras.ai/v1', chat: ''},
  {id: 'zai', name: 'Z.ai · 智谱国际', url: 'https://api.z.ai/api/paas/v4', chat: ''},
  {id: 'kimi-global', name: 'Kimi 国际', url: 'https://api.moonshot.ai/v1', chat: 'kimi-k3.1-pro'},
  {id: 'siliconflow-global', name: 'SiliconFlow 国际', url: 'https://api.siliconflow.com/v1', chat: '', asr: 'FunAudioLLM/SenseVoiceSmall', tts: 'FunAudioLLM/CosyVoice2-0.5B', voice: 'FunAudioLLM/CosyVoice2-0.5B:alex'},
];
const roles = {
  chat: {title: '对话模型', prefix: 'online', field: 'ai_provider'},
  asr: {title: '语音识别', prefix: 'online_asr', field: 'asr_provider'},
  tts: {title: '语音合成', prefix: 'online_tts', field: 'tts_provider'},
};
const plainUrl = url => url.trim().replace(/\/+$/, '');
const providerOf = url => providers.find(p => p.url === plainUrl(url));
/** Services as they are being edited; null while nothing was changed. */
let draft = null, typedKeys = {}, modelLists = {}, aiRole = 'chat', promptInfo = null;

/** What `auto` of older settings stands for. */
function fromConfig(c) {
  const pick = {};
  for (const role of Object.values(roles)) for (const f of [role.field, role.prefix + '_model', role.prefix + '_base_url']) pick[f] = c[f];
  Object.assign(pick, {online_voice: c.online_voice, ollama_url: c.ollama_url, text_model: c.text_model, audio_model: c.audio_model, voice_mode: c.voice_mode});
  const shared = c.ai_provider === 'online' && c.online_audio;
  if (pick.asr_provider === 'auto') pick.asr_provider = shared ? 'chat' : c.voice_mode === 'muse-transcribe' ? 'muse' : 'local';
  if (pick.tts_provider === 'auto') pick.tts_provider = shared ? 'chat' : 'local';
  if (pick.asr_provider === 'local' && c.voice_mode === 'audio-direct' && c.ai_provider === 'local') pick.asr_provider = 'direct';
  return pick;
}
const services = () => draft || fromConfig(state.config);
/** Which address a role uses: its own or that of the conversation. */
const slotOf = (d, role) => role !== 'chat' && ['chat', 'chat_model'].includes(d[roles[role].field]) ? 'chat' : role;

function edit(change) {
  draft = {...services(), ...change};
  if (draft.ai_provider === 'local') for (const r of ['asr', 'tts']) if (['chat', 'chat_model'].includes(draft[roles[r].field])) draft[roles[r].field] = 'local';
  if (draft.ai_provider === 'online' && draft.asr_provider === 'direct') draft.asr_provider = 'local';
  pages.ai.services(true);
}
/** The model for a role that is going to share the service of the conversation. */
function sharedModel(role, source) {
  const d = services(), known = providerOf(d.online_base_url), field = roles[role].prefix + '_model';
  // A name the user typed is not known here and stays.
  if (role === 'chat' || source !== 'chat' || !known?.[role] || d[field] && !providers.some(p => p[role] === d[field])) return {};
  return {[field]: known[role], ...(role === 'tts' ? {online_voice: known.voice || 'alloy'} : {})};
}
/** Take over address and models that are known for a provider. */
function choose(role, provider) {
  const change = {[roles[role].prefix + '_base_url']: provider.url};
  const d = {...services(), ...change};
  for (const r of role === 'chat' ? ['chat', 'asr', 'tts'] : [role]) {
    if (r !== role && slotOf(d, r) !== 'chat') continue;
    change[roles[r].prefix + '_model'] = provider[r] || '';
    if (r === 'tts') change.online_voice = provider.voice || 'alloy';
  }
  delete typedKeys[role]; delete modelLists[role];
  edit(change);
}

function onlineFields(d, role) {
  const {prefix} = roles[role], url = d[prefix + '_base_url'], known = providerOf(url), saved = state[prefix + '_key_configured'] && plainUrl(url) === state.config[prefix + '_base_url'];
  const list = providers.filter(p => role === 'chat' || p[role]);
  const custom = !known || !list.includes(known);
  return `<label class="field"><span>服务商</span><select data-change="ai-provider" data-role="${role}">${options([...list.map(p => [p.id, p.name]), ['', '自定义…']], custom ? '' : known.id)}</select></label>
    ${custom ? `<label class="field"><span>接口地址</span><input data-input="ai-typed" data-change="ai-field" data-name="${prefix}_base_url" value="${esc(url)}" placeholder="https://…/v1" spellcheck="false"></label>` : ''}
    <label class="field"><span>API 密钥</span><input type="password" data-input="ai-key" data-role="${role}" value="${esc(typedKeys[role] || '')}" placeholder="${saved ? '已保存，留空则不变' : '粘贴服务商提供的密钥'}" autocomplete="off">${known?.hint ? `<small>${known.hint}</small>` : ''}</label>
    ${modelField(d, role)}`;
}
function modelField(d, role) {
  const name = roles[role].prefix + '_model', list = modelLists[role];
  return `<label class="field"><span>模型</span><span class="line"><input data-input="ai-typed" data-change="ai-field" data-name="${name}" value="${esc(d[name])}" list="models-${role}" placeholder="模型名称" spellcheck="false"><datalist id="models-${role}">${(list || []).map(m => `<option value="${esc(m)}">`).join('')}</datalist>
    ${button(icon('RefreshCw') + '模型列表', 'ai-models', `data-role="${role}"`)}</span>${list ? `<small>共 ${list.length} 个模型，点击输入框选择。</small>` : ''}</label>`;
}
const localModel = (d, field, label) => `<label class="field"><span>${label}</span><span class="line"><input data-input="ai-typed" data-change="ai-field" data-name="${field}" value="${esc(d[field])}" list="models-local" spellcheck="false"><datalist id="models-local">${(modelLists.local || []).map(m => `<option value="${esc(m)}">`).join('')}</datalist>
  ${button(icon('RefreshCw') + '模型列表', 'ai-models', 'data-role="local"')}</span></label>`;
const localAddress = d => `<label class="field"><span>Ollama 服务地址</span><input data-input="ai-typed" data-change="ai-field" data-name="ollama_url" value="${esc(d.ollama_url)}" spellcheck="false"></label>`;
const choices = (role, list, value) => `<div class="choices" role="radiogroup" aria-label="${roles[role].title}">${list.map(([id, title, text]) =>
  `<button type="button" role="radio" aria-checked="${id === value}" data-act="ai-source" data-role="${role}" data-id="${id}"><strong>${title}</strong><small>${text}</small></button>`).join('')}</div>`;

/** Services being edited as the settings of the program. */
function settingsOf(d) {
  const change = {...d};
  // The local audio model that answers by itself is a mode, not a service.
  change.voice_mode = change.asr_provider === 'direct' ? 'audio-direct' : change.asr_provider === 'muse' ? 'muse-transcribe' : 'standard';
  if (change.asr_provider === 'direct') change.asr_provider = 'local';
  change.online_audio = change.asr_provider === 'chat' && change.tts_provider === 'chat';
  // Unused services keep their fields, even if those are incomplete.
  for (const {prefix, field} of Object.values(roles)) {
    const own = change[field] === 'online', shared = change[field] === 'chat';
    if (!own) delete change[prefix + '_base_url'];
    if (!own && !shared) delete change[prefix + '_model'];
  }
  if (!['online', 'chat'].includes(change.tts_provider)) delete change.online_voice;
  return change;
}

/** What a role uses, in a few words. */
function roleSummary(d, role) {
  if (role === 'chat') return d.ai_provider === 'online' ? d.online_model : d.text_model;
  const source = d[roles[role].field];
  return {chat_model: d.online_model, muse: 'Meta Muse', local: d.audio_model, direct: d.audio_model}[source] || d[roles[role].prefix + '_model'];
}
const contextField = () => `<label class="field"><span>上下文长度</span><select data-change="number" data-name="audio_context">${options([['4096', '4096 tokens'], ['8192', '8192 tokens']], String(state.config.audio_context))}</select></label>`;

pages.ai = {
  title: 'AI 模型', subtitle: '对话、语音识别与语音合成',
  draw: () => layout('<section class="card" id="ai-services"></section>',
    card('系统提示词', '<div id="ai-prompt" class="flow"></div>', {name: 'MessageSquareText', hint: '定义助手的身份、语气与回答方式'}) +
    card('播报与字幕', '<div id="ai-voice" class="settings"></div>', {name: 'AudioLines'})),
  enter() { if (!promptInfo) get('/api/tools').then(info => { promptInfo = info.prompts; this.update(); }).catch(() => {}); },
  leave() { draft = null; typedKeys = {}; },
  update(all) {
    if (current !== 'ai') return;
    if (all || !draft) this.services();
    const c = state.config;
    put('#ai-voice', `<div><label class="field"><span>播报音量 <output data-volume>${c.voice_volume}%</output></span><input type="range" min="0" max="200" step="5" value="${c.voice_volume}" data-input="volume-show" data-change="volume"></label>
      <p class="note">不同服务的响度已自动校准，100% 与音乐响度接近。</p></div>` +
      setting('实时字幕', `<select data-change="captions" aria-label="实时字幕">${options([['auto', '仅本机识别时'], ['on', '始终显示'], ['off', '关闭']], c.captions)}</select>`, '说话时在屏幕显示文字。使用在线识别会增加请求次数'));
    put('#ai-prompt', `<textarea rows="9" data-change="prompt" maxlength="8000" aria-label="系统提示词">${esc(c.system_prompt)}</textarea>
      <div class="line">${button('查看内置规则', 'prompt-rules', promptInfo ? '' : 'disabled', 'link')}<span class="grow"></span>${promptInfo && c.system_prompt !== promptInfo.default ? button('恢复默认', 'prompt-reset') : ''}</div>`);
  },
  services() {
    const d = services(), [, how, ready] = aiSummary();
    const loaded = state.model_memory.models || [];
    const bodies = {
      chat: () => choices('chat', [['online', '在线服务', 'OpenAI 兼容接口，需要 API 密钥'], ['local', '本机 Ollama', '离线运行，占用本机内存']], d.ai_provider) +
        `<div class="columns">${d.ai_provider === 'online' ? onlineFields(d, 'chat') : localAddress(d) + localModel(d, 'text_model', '对话模型')}</div>`,
      asr: () => {
        const hearsItself = state.audio_chat_models.includes(d.online_model.trim());
        const list = [...(d.ai_provider === 'online' ? [['chat', '与对话模型同一服务', '共用地址与密钥'], ...(hearsItself || d.asr_provider === 'chat_model' ? [['chat_model', '对话模型转写', '无需单独的识别模型，速度较慢']] : [])] : [['direct', '本机音频模型直答', '识别与回答由同一模型完成']]),
          ['online', '其他在线服务', '单独配置地址与密钥'], ['local', '本机 Ollama', '录音不离开本机'], ['muse', 'Meta Muse', '需要 Meta Model API 密钥']];
        return choices('asr', list, d.asr_provider) + `<div class="columns">${d.asr_provider === 'online' ? onlineFields(d, 'asr') : d.asr_provider === 'chat' ? modelField(d, 'asr') :
          d.asr_provider === 'local' || d.asr_provider === 'direct' ? localAddress(d) + localModel(d, 'audio_model', '音频模型') + contextField() :
          d.asr_provider === 'muse' ? `<label class="field"><span>Meta Model API 密钥</span><input type="password" data-input="ai-key" data-role="muse" value="${esc(typedKeys.muse || '')}" placeholder="已保存则留空" autocomplete="off"></label>` : '<p class="note">录音由对话模型转写，不需要其他设置。</p>'}</div>`;
      },
      tts: () => choices('tts', [...(d.ai_provider === 'online' ? [['chat', '与对话模型同一服务', '共用地址与密钥']] : []), ['online', '其他在线服务', '单独配置地址与密钥'], ['local', '本机 Ollama', '离线合成']], d.tts_provider) +
        `<div class="columns">${d.tts_provider === 'local' ? localAddress(d) + localModel(d, 'audio_model', '音频模型（与语音识别共用）') :
          (d.tts_provider === 'online' ? onlineFields(d, 'tts') : modelField(d, 'tts')) + `<label class="field"><span>音色</span><input data-input="ai-typed" data-change="ai-field" data-name="online_voice" value="${esc(d.online_voice)}" spellcheck="false"></label>`}</div>`,
    };
    const shared = ['asr', 'tts'].filter(r => d[roles[r].field] === 'chat' && !providerOf(d.online_base_url)?.[r]);
    const el = $('#ai-services');
    const html = `<header><span class="card-icon green">${icon('Bot')}</span><div class="grow"><h2>模型服务</h2><p><span class="dot ${ready ? 'on' : ''}"></span> ${esc(how)}${loaded.length && state.config.ai_provider !== 'online' ? ` · 已载入 ${esc(loaded.join('、'))}` : ''}</p></div>${button(icon('Zap') + (aiRole === 'chat' ? '测试连接' : '测试语音'), 'ai-test')}</header>
      <div class="roles" role="tablist">${Object.entries(roles).map(([id, r]) => `<button type="button" role="tab" aria-selected="${id === aiRole}" data-act="ai-role" data-id="${id}">${r.title}<small>${esc(roleSummary(d, id))}</small></button>`).join('')}</div>
      <div class="flow">${bodies[aiRole]()}</div>
      ${state.tools_refused ? '<p class="note bad">当前对话模型不支持工具调用，查询类功能受限，建议更换模型。</p>' : ''}
      ${shared.includes(aiRole) ? `<p class="note bad">无法确认该服务是否支持${roles[aiRole].title}。如不可用，请选择“其他在线服务”。</p>` : ''}
      <footer class="line ${draft ? 'changed' : ''}">${draft ? '<span class="grow">有未保存的修改</span>' + button('放弃', 'ai-reset') : '<span class="grow"></span>'}<button class="primary" data-act="ai-save" ${draft || Object.values(typedKeys).some(Boolean) ? '' : 'disabled'}>保存</button></footer>`;
    // Redraw while keeping the field somebody is in.
    const field = document.activeElement, name = el.contains(field) && (field.dataset.name || field.dataset.role && field.dataset.input);
    if (el.drawn !== html) { el.drawn = html; el.innerHTML = html; if (name) $(`[data-name="${name}"]`, el)?.focus(); }
  },
};
Object.assign(acts, {
  'ai-role': el => { aiRole = el.dataset.id; pages.ai.services(); },
  'ai-source': el => edit({[roles[el.dataset.role].field]: el.dataset.id, ...sharedModel(el.dataset.role, el.dataset.id)}),
  'ai-provider': el => { const p = providers.find(p => p.id === el.value); if (p) choose(el.dataset.role, p); else edit({[roles[el.dataset.role].prefix + '_base_url']: ''}); },
  // Remember every letter, so that nothing can be lost to a redraw.
  'ai-typed': el => { draft = {...services(), [el.dataset.name]: el.value.trim()}; $('[data-act=ai-save]').disabled = false; },
  'ai-field': el => edit({[el.dataset.name]: el.value.trim()}),
  'ai-key': el => { typedKeys[el.dataset.role] = el.value.trim(); $('[data-act=ai-save]').disabled = false; },
  'ai-reset': () => { draft = null; typedKeys = {}; pages.ai.services(); },
  'ai-models': el => busy(el, async () => {
    const role = el.dataset.role, d = services(), slot = role === 'local' ? 'local' : slotOf(d, role);
    const body = slot === 'local' ? {role: 'local', base_url: d.ollama_url} : {role: slot, base_url: d[roles[slot].prefix + '_base_url'], api_key: typedKeys[slot] || ''};
    modelLists[role] = (await post('/api/online/models', body)).models;
    pages.ai.services();
  }, '读取中…'),
  'ai-test': el => busy(el, async () => {
    const d = services(), seconds = ms => (ms / 1000).toFixed(1) + ' 秒';
    if (aiRole !== 'chat') {
      if (Object.values(typedKeys).some(Boolean)) return toast('请先保存密钥，再测试语音。', true);
      const r = await post('/api/online/voice', settingsOf(d));
      toast(`合成 ${seconds(r.voice_ms)}后开始出声；识别用了 ${seconds(r.words_ms)}，听到“${r.words}”`);
    } else if (d.ai_provider === 'local') {
      const {models} = await post('/api/online/models', {role: 'local', base_url: d.ollama_url});
      const has = name => models.some(m => m === name || m === name + ':latest');
      toast(has(d.text_model) ? '本机模型可用。' : `Ollama 正在运行，但未安装 ${d.text_model}。`, !has(d.text_model));
    } else {
      const r = await post('/api/online/test', {online_base_url: d.online_base_url, online_model: d.online_model, online_api_key: typedKeys.chat || ''});
      toast(`${r.message}用时 ${seconds(r.latency_ms)}`);
    }
  }, '测试中…'),
  async 'ai-save'(el) {
    const change = settingsOf(services());
    for (const [role, {prefix, field}] of Object.entries(roles)) {
      if (change[field] === 'online' && typedKeys[role]) change[prefix + '_api_key'] = typedKeys[role];
    }
    if (change.asr_provider === 'muse' && typedKeys.muse) change.muse_key = typedKeys.muse;
    return busy(el, async () => {
      const answer = await post('/api/config', change);
      Object.assign(state, answer);
      draft = null; typedKeys = {};
      toast('已保存');
    }).then(() => pages.ai.services());
  },
  captions: el => save({captions: el.value}),
  prompt: el => save({system_prompt: el.value}),
  'prompt-reset': () => { if (confirm('恢复默认的系统提示词？当前内容会被替换。')) return save({system_prompt: promptInfo.default}, '已恢复默认'); },
  'prompt-rules': () => openDialog('内置规则', `<p class="note">除系统提示词外，程序会按情况附加以下规则。</p>${promptInfo.rules.map(([when, text]) => `<h3>${esc(when)}</h3><pre>${esc(text)}</pre>`).join('')}`),
});
