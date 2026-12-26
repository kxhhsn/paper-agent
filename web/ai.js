'use strict';
// The services that answer, listen and speak, and how they should do it. The
// services are the only settings with a button for saving, because address,
// key and model belong together.

// Missing capability = no compatible preset. An empty chat model means that
// the service expects a name of its own or a choice from the list.
const providers = [
  {id: 'mimo', name: '小米 MiMo', url: 'https://api.xiaomimimo.com/v1', chat: 'mimo-v2.6-flash', asr: 'mimo-v2.5-asr', tts: 'mimo-v2.5-tts',
    voice: 'mimo_default', hint: '使用小米 MiMo 开放平台的按量计费 API 密钥。'},
  {id: 'deepseek', name: 'DeepSeek', url: 'https://api.deepseek.com', chat: 'deepseek-flash'},
  {id: 'qwen', name: '阿里云百炼 · 通义千问', url: 'https://dashscope.aliyuncs.com/compatible-mode/v1', chat: 'qwen-plus',
    hint: '默认为北京地域，其他地域请选择“自定义”。'},
  {id: 'glm', name: '智谱 GLM', url: 'https://open.bigmodel.cn/api/paas/v4', chat: 'glm-4.7'},
  {id: 'kimi', name: '月之暗面 Kimi', url: 'https://api.moonshot.cn/v1', chat: 'kimi-k3.1-pro'},
  {id: 'doubao', name: '火山方舟 · 豆包', url: 'https://ark.cn-beijing.volces.com/api/v3', chat: '',
    hint: '填写已开通的模型 ID，或自己的 ep- 推理接入点。'},
  {id: 'minimax', name: 'MiniMax', url: 'https://api.minimax.cn/v1', chat: 'MiniMax-M4'},
  {id: 'siliconflow', name: '硅基流动', url: 'https://api.siliconflow.cn/v1', chat: '', asr: 'FunAudioLLM/SenseVoiceSmall',
    tts: 'FunAudioLLM/CosyVoice2-0.5B', voice: 'FunAudioLLM/CosyVoice2-0.5B:alex'},
  {id: 'hunyuan', name: '腾讯混元', url: 'https://api.hunyuan.cloud.tencent.com/v1', chat: 'hunyuan-turbos-latest'},
  {id: 'qianfan', name: '百度智能云千帆', url: 'https://qianfan.baidubce.com/v2', chat: ''},
  {id: 'spark', name: '讯飞星火', url: 'https://spark-api-open.xf-yun.com/v1', chat: 'generalv3.5', hint: '密钥填写讯飞 HTTP 服务的 APIPassword。'},
  {id: 'step', name: '阶跃星辰', url: 'https://api.stepfun.com/v1', chat: ''},
  {id: 'modelscope', name: '魔搭 ModelScope', url: 'https://api-inference.modelscope.cn/v1', chat: ''},
  {id: 'openai', name: 'OpenAI', url: 'https://api.openai.com/v1', chat: 'gpt-4o-mini', asr: 'whisper-1', tts: 'tts-1', voice: 'alloy'},
  {id: 'gemini', name: 'Google Gemini', url: 'https://generativelanguage.googleapis.com/v1beta/openai', chat: ''},
  {id: 'claude', name: 'Anthropic Claude', url: 'https://api.anthropic.com/v1', chat: '',
    hint: '使用 OpenAI 兼容模式。读不到模型列表时，请直接填写模型 ID。'},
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
  {id: 'siliconflow-global', name: 'SiliconFlow 国际', url: 'https://api.siliconflow.com/v1', chat: '', asr: 'FunAudioLLM/SenseVoiceSmall',
    tts: 'FunAudioLLM/CosyVoice2-0.5B', voice: 'FunAudioLLM/CosyVoice2-0.5B:alex'},
];
/** Voices that come with models, as their makers list them. */
const cosyVoices = {
  alex: '沉稳男声', benjamin: '低沉男声', charles: '磁性男声', david: '欢快男声',
  anna: '沉稳女声', bella: '激情女声', claire: '温柔女声', diana: '欢快女声',
};
const voices = [
  [/^mimo-/i, [['mimo_default', '默认'], ['冰糖', '中文女声'], ['茉莉', '中文女声'], ['苏打', '中文男声'], ['白桦', '中文男声'],
    ['Mia', '英文女声'], ['Chloe', '英文女声'], ['Milo', '英文男声'], ['Dean', '英文男声']]],
  [/cosyvoice2/i, Object.entries(cosyVoices).map(([name, about]) => [`FunAudioLLM/CosyVoice2-0.5B:${name}`, about])],
  [/^tts-1|^gpt-4o.*tts/i, ['alloy', 'ash', 'coral', 'echo', 'fable', 'nova', 'onyx', 'sage', 'shimmer'].map(name => [name])],
];
const roles = {
  chat: {title: '对话模型', prefix: 'online', field: 'ai_provider'},
  asr: {title: '语音识别', prefix: 'online_asr', field: 'asr_provider'},
  tts: {title: '语音合成', prefix: 'online_tts', field: 'tts_provider'},
};
const plainUrl = url => url.trim().replace(/\/+$/, '');
const providerOf = url => providers.find(p => p.url === plainUrl(url));
/** Services as they are being edited; null while nothing was changed. */
let draft = null, typedKeys = {}, modelLists = {}, aiRole = 'chat', usualPrompt = '';

/** What `auto` of older settings stands for. */
function fromConfig(c) {
  const pick = {};
  for (const {field, prefix} of Object.values(roles)) for (const f of [field, prefix + '_model', prefix + '_base_url']) pick[f] = c[f];
  for (const f of ['online_voice', 'ollama_url', 'text_model', 'audio_model', 'voice_mode']) pick[f] = c[f];
  const shared = c.ai_provider === 'online' && c.online_audio;
  for (const f of ['asr_provider', 'tts_provider']) if (pick[f] === 'auto') pick[f] = shared ? 'chat' : 'local';
  if (pick.asr_provider === 'local' && c.voice_mode === 'audio-direct' && c.ai_provider === 'local') pick.asr_provider = 'direct';
  return pick;
}
const services = () => draft || fromConfig(state.config);
/** Which address a role uses: its own or that of the conversation. */
const slotOf = (d, role) => role !== 'chat' && ['chat', 'chat_model'].includes(d[roles[role].field]) ? 'chat' : role;

function edit(change) {
  draft = {...services(), ...change};
  if (draft.ai_provider === 'local') {
    for (const {field} of [roles.asr, roles.tts]) if (['chat', 'chat_model'].includes(draft[field])) draft[field] = 'local';
  }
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
  delete typedKeys[role];
  edit(change);
}

// ------------------------------------------------------------------ fields

/** A field of the services. Every letter is kept, see `ai-typed`. */
const editable = (name, d) => `data-input="ai-typed" data-change="ai-field" data-name="${name}" value="${esc(d[name])}"`;
function onlineFields(d, role) {
  const {prefix} = roles[role], url = d[prefix + '_base_url'], known = providerOf(url);
  const saved = state[prefix + '_key_configured'] && plainUrl(url) === state.config[prefix + '_base_url'];
  const list = providers.filter(p => role === 'chat' || p[role]), custom = !known || !list.includes(known);
  const names = [...list.map(p => [p.id, p.name]), ['', '自定义…']];
  return `<label class="field"><span>服务商</span>
      <select data-change="ai-provider" data-role="${role}">${options(names, custom ? '' : known.id)}</select></label>
    ${custom ? `<label class="field"><span>接口地址</span>
      <input ${editable(prefix + '_base_url', d)} placeholder="https://…/v1" spellcheck="false"></label>` : ''}
    <label class="field"><span>API 密钥</span>
      <input type="password" data-input="ai-key" data-role="${role}" value="${esc(typedKeys[role] || '')}" autocomplete="off"
        placeholder="${saved ? '已保存，留空则不变' : '粘贴服务商提供的密钥'}">${known?.hint ? `<small>${known.hint}</small>` : ''}</label>
    ${modelField(d, role)}`;
}
const modelField = (d, role, name = roles[role].prefix + '_model', label = '模型') =>
  `<label class="field"><span>${label}</span><span class="line">${chooser('models', `${editable(name, d)} data-models="${role}" placeholder="模型名称"`)}
    ${small('RefreshCw', '重新读取模型列表', 'ai-models')}</span></label>`;
const localModel = (d, field, label) => modelField(d, 'local', field, label);
const localAddress = d => `<label class="field"><span>Ollama 服务地址</span><input ${editable('ollama_url', d)} spellcheck="false"></label>`;
const voiceField = d => `<label class="field"><span>音色</span>${chooser('voices', editable('online_voice', d))}</label>`;
const contextField = () => `<label class="field"><span>上下文长度</span><select data-change="number" data-name="audio_context">
  ${options([['4096', '4096 tokens'], ['8192', '8192 tokens']], String(state.config.audio_context))}</select></label>`;
const choices = (role, list, value) => `<div class="choices" role="radiogroup" aria-label="${roles[role].title}">${list.map(([id, title, text]) =>
  `<button type="button" role="radio" aria-checked="${id === value}" data-act="ai-source" data-role="${role}" data-id="${id}">
    <strong>${title}</strong><small>${text}</small></button>`).join('')}</div>`;

/** What models are for, by their names. It only decides about their order. */
const madeFor = {
  asr: /asr|whisper|transcri|sensevoice|paraformer|\bstt/i,
  tts: /tts|cosyvoice|speech/i,
  others: /embed|rerank|\bbge|moderation|image|dall-e|sora|seedream|seedance|flux|kolors|diffusion|video|wanx/i,
};
/** Models that need more than a text and the name of a voice. */
const unusable = name => /voice-?clone/i.test(name) ? '需要录音样本，不支持' : /voice-?design/i.test(name) ? '需要音色描述，不支持' : '';
/** The models of the service a role uses, asked for once per address and key. */
async function modelsOf(role, refresh) {
  const d = services(), slot = role === 'local' ? 'local' : slotOf(d, role);
  const body = slot === 'local' ? {role: 'local', base_url: d.ollama_url}
    : {role: slot, base_url: d[roles[slot].prefix + '_base_url'], api_key: typedKeys[slot] || ''};
  const from = JSON.stringify(body);
  if (refresh || modelLists[slot]?.from !== from) modelLists[slot] = {from, models: (await post('/api/online/models', body)).models};
  return modelLists[slot].models;
}
lists.models = async (field, refresh) => {
  const role = field.dataset.models, all = (await modelsOf(role, refresh)).map(name => [name, unusable(name), !!unusable(name)]);
  if (role === 'local') return [['', all]];
  const fits = ([name, , no]) => !no && (role === 'chat' ? !Object.values(madeFor).some(words => words.test(name)) : madeFor[role].test(name));
  const first = all.filter(fits), rest = all.filter(entry => !fits(entry));
  const title = {chat: '对话', asr: '语音识别', tts: '语音合成'}[role];
  return first.length ? [[`${title}模型 ${first.length} 个`, first], [`其他模型 ${rest.length} 个`, rest]] : [['', all]];
};
lists.voices = () => {
  const known = voices.find(([model]) => model.test(services().online_tts_model));
  if (!known) throw new Error('没有这个模型的音色列表，请按服务商的说明填写。');
  return [['', known[1]]];
};

// -------------------------------------------------------------------- page

/** Services being edited as the settings of the program. */
function settingsOf(d) {
  const change = {...d};
  // The local audio model that answers by itself is a mode, not a service.
  change.voice_mode = change.asr_provider === 'direct' ? 'audio-direct' : 'standard';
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
  return {chat_model: d.online_model, local: d.audio_model, direct: d.audio_model}[source] || d[roles[role].prefix + '_model'];
}

pages.ai = {
  title: 'AI 模型', subtitle: '对话、语音识别与语音合成',
  draw: () => layout('<section class="card" id="ai-services"></section>',
    card('系统提示词', '<div id="ai-prompt" class="flow"></div>', {name: 'MessageSquareText', hint: '定义助手的身份、语气与回答方式'}) +
    card('实时字幕', '<div id="ai-captions" class="settings"></div>', {name: 'AudioLines'})),
  enter() {
    if (!usualPrompt) get('/api/tools').then(({prompt}) => { usualPrompt = prompt; if (current === 'ai') drawPage(); }).catch(() => {});
  },
  leave() { draft = null; typedKeys = {}; },
  update(all) {
    if (current !== 'ai') return;
    if (all || !draft) this.services();
    const {captions, system_prompt: prompt} = state.config;
    put('#ai-captions', setting('说话时显示文字', `<select data-change="captions" aria-label="实时字幕">
      ${options([['auto', '仅本机识别时'], ['on', '始终显示'], ['off', '关闭']], captions)}</select>`, '使用在线识别时会增加请求次数'));
    put('#ai-prompt', `<textarea rows="9" data-change="prompt" maxlength="8000" aria-label="系统提示词">${esc(prompt)}</textarea>` +
      (usualPrompt && prompt !== usualPrompt ? `<div class="line"><span class="grow"></span>${button('恢复默认', 'prompt-reset')}</div>` : ''));
  },
  chat(d) {
    const kinds = [['online', '在线服务', 'OpenAI 兼容接口，需要 API 密钥'], ['local', '本机 Ollama', '离线运行，占用本机内存']];
    return choices('chat', kinds, d.ai_provider) +
      `<div class="columns">${d.ai_provider === 'online' ? onlineFields(d, 'chat') : localAddress(d) + localModel(d, 'text_model', '对话模型')}</div>`;
  },
  asr(d) {
    const online = d.ai_provider === 'online', source = d.asr_provider;
    const hears = state.audio_chat_models.includes(d.online_model.trim()) || source === 'chat_model';
    const kinds = [
      ...(online ? [['chat', '与对话模型同一服务', '共用地址与密钥']] : [['direct', '本机音频模型直答', '识别与回答由同一模型完成']]),
      ...(online && hears ? [['chat_model', '对话模型转写', '无需单独的识别模型，速度较慢']] : []),
      ['online', '其他在线服务', '单独配置地址与密钥'], ['local', '本机 Ollama', '录音不离开本机'],
    ];
    const fields = {
      online: () => onlineFields(d, 'asr'), chat: () => modelField(d, 'asr'),
      chat_model: () => '<p class="note">录音由对话模型转写，不需要其他设置。</p>',
    }[source] || (() => localAddress(d) + localModel(d, 'audio_model', '音频模型') + contextField());
    return choices('asr', kinds, source) + `<div class="columns">${fields()}</div>`;
  },
  tts(d) {
    const kinds = [
      ...(d.ai_provider === 'online' ? [['chat', '与对话模型同一服务', '共用地址与密钥']] : []),
      ['online', '其他在线服务', '单独配置地址与密钥'], ['local', '本机 Ollama', '离线合成'],
    ];
    const fields = {
      local: () => localAddress(d) + localModel(d, 'audio_model', '音频模型（与语音识别共用）'),
      online: () => onlineFields(d, 'tts') + voiceField(d), chat: () => modelField(d, 'tts') + voiceField(d),
    }[d.tts_provider];
    return choices('tts', kinds, d.tts_provider) + `<div class="columns">${fields()}</div>`;
  },
  services() {
    const d = services(), [, how, ready] = aiSummary(), loaded = state.model_memory.models || [];
    const shares = role => role !== 'chat' && d[roles[role].field] === 'chat' && !providerOf(d.online_base_url)?.[role];
    const memory = loaded.length && state.config.ai_provider !== 'online' ? ` · 已载入 ${loaded.join('、')}` : '';
    const tabs = Object.entries(roles).map(([id, r]) => `<button type="button" role="tab" aria-selected="${id === aiRole}" data-act="ai-role"
      data-id="${id}">${r.title}<small>${esc(roleSummary(d, id))}</small></button>`);
    const unsaved = draft || Object.values(typedKeys).some(Boolean);
    const html = `<header><span class="card-icon green">${icon('Bot')}</span>
        <div class="grow"><h2>模型服务</h2><p><span class="dot ${ready ? 'on' : ''}"></span> ${esc(how + memory)}</p></div>
        ${button(icon('Zap') + (aiRole === 'chat' ? '测试连接' : '测试语音'), 'ai-test')}</header>
      <div class="roles" role="tablist">${tabs.join('')}</div><div class="flow">${this[aiRole](d)}</div>
      ${state.tools_refused ? '<p class="note bad">当前对话模型不支持工具调用，查询类功能受限，建议更换模型。</p>' : ''}
      ${shares(aiRole) ? `<p class="note bad">无法确认该服务是否支持${roles[aiRole].title}。如不可用，请选择“其他在线服务”。</p>` : ''}
      <footer class="line ${draft ? 'changed' : ''}"><span class="grow">${draft ? '有未保存的修改' : ''}</span>
        ${draft ? button('放弃', 'ai-reset') : ''}<button class="primary" data-act="ai-save" ${unsaved ? '' : 'disabled'}>保存</button></footer>`;
    // Redraw while keeping the field somebody is in.
    const el = $('#ai-services'), field = document.activeElement, name = el.contains(field) && field.dataset.name;
    if (el.drawn === html) return;
    el.drawn = html; el.innerHTML = html;
    if (name) $(`[data-name="${name}"]`, el)?.focus();
  },
};
Object.assign(acts, {
  'ai-role': el => { aiRole = el.dataset.id; pages.ai.services(); },
  'ai-source': el => edit({[roles[el.dataset.role].field]: el.dataset.id, ...sharedModel(el.dataset.role, el.dataset.id)}),
  'ai-provider'(el) {
    const provider = providers.find(p => p.id === el.value);
    if (provider) choose(el.dataset.role, provider); else edit({[roles[el.dataset.role].prefix + '_base_url']: ''});
  },
  // Remember every letter, so that nothing can be lost to a redraw.
  'ai-typed': el => { draft = {...services(), [el.dataset.name]: el.value.trim()}; $('[data-act=ai-save]').disabled = false; },
  'ai-field': el => edit({[el.dataset.name]: el.value.trim()}),
  'ai-key': el => { typedKeys[el.dataset.role] = el.value.trim(); $('[data-act=ai-save]').disabled = false; },
  'ai-reset': () => { draft = null; typedKeys = {}; pages.ai.services(); },
  'ai-models': el => { const field = $('[data-list]', el.parentElement); field.focus(); return showList(field, true); },
  'ai-test': el => busy(el, async () => {
    const d = services(), seconds = ms => (ms / 1000).toFixed(1) + ' 秒';
    if (aiRole !== 'chat') {
      if (Object.values(typedKeys).some(Boolean)) return toast('请先保存密钥，再测试语音。', true);
      const r = await post('/api/online/voice', settingsOf(d));
      toast(`合成 ${seconds(r.voice_ms)}后开始出声；识别用了 ${seconds(r.words_ms)}，听到“${r.words}”`);
    } else if (d.ai_provider === 'local') {
      const models = await modelsOf('local', true), has = name => models.some(m => m === name || m === name + ':latest');
      toast(has(d.text_model) ? '本机模型可用。' : `Ollama 正在运行，但未安装 ${d.text_model}。`, !has(d.text_model));
    } else {
      const change = {online_base_url: d.online_base_url, online_model: d.online_model, online_api_key: typedKeys.chat || ''};
      const r = await post('/api/online/test', change);
      toast(`${r.message}用时 ${seconds(r.latency_ms)}`);
    }
  }, '测试中…'),
  async 'ai-save'(el) {
    const change = settingsOf(services());
    for (const [role, {prefix, field}] of Object.entries(roles)) {
      if (change[field] === 'online' && typedKeys[role]) change[prefix + '_api_key'] = typedKeys[role];
    }
    await busy(el, async () => {
      Object.assign(state, await post('/api/config', change));
      draft = null; typedKeys = {};
      toast('已保存');
    });
    pages.ai.services();
  },
  captions: el => save({captions: el.value}),
  prompt: el => save({system_prompt: el.value}),
  'prompt-reset': () => { if (confirm('恢复默认的系统提示词？当前内容会被替换。')) return save({system_prompt: usualPrompt}, '已恢复默认'); },
});
