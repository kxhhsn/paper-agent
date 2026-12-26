'use strict';
// Asks for the password, or lets the first visitor choose it.

const form = document.getElementById('login'), fields = form.elements;
const show = (id, text) => { document.getElementById(id).textContent = text; };
let choosing = false;

async function ask(options) {
  let response;
  try { response = await fetch('/api/login', {cache: 'no-store', ...options}); }
  catch { throw new Error('Paper Agent 没有响应，请确认它还在运行。'); }
  const result = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(result.error || '操作没有成功。');
  return result;
}

async function start() {
  const state = await ask();
  if (state.open) return location.reload();
  choosing = state.new;
  show('about', choosing ? '首次使用，请设置访问密码' : '请输入访问密码');
  show('label', choosing ? '访问密码（至少 8 个字符）' : '访问密码');
  document.getElementById('twice').hidden = !choosing;
  document.getElementById('forgotten').hidden = choosing;
  fields.password.autocomplete = choosing ? 'new-password' : 'current-password';
  fields.again.required = choosing;
  form.querySelector('button').textContent = choosing ? '设置并进入' : '登录';
  form.hidden = false;
  fields.password.focus();
}

form.addEventListener('submit', async event => {
  event.preventDefault();
  const button = form.querySelector('button'), password = fields.password.value;
  if (choosing && password !== fields.again.value) return show('problem', '两次输入的密码不一致。');
  show('problem', '');
  button.disabled = true;
  try {
    // A server often does not know where its user is.
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    await ask({method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({password, zone})});
    location.reload();
  } catch (error) {
    show('problem', error.message);
    button.disabled = false;
    fields.password.select();
  }
});
start().catch(error => { form.hidden = false; show('problem', error.message); });
