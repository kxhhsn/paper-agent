// Whether the user is signed in on the start page. `A` is {provider}.
if (document.readyState === 'loading') return {};
const visible = e => {
  if (!e) return false;
  const box = e.getBoundingClientRect();
  return box.width > 0 && box.height > 0 && getComputedStyle(e).visibility === 'visible' && getComputedStyle(e).opacity !== '0';
};
const pick = (selector, name) => [...document.querySelectorAll(selector)].find(e =>
  visible(e) && (!name || e.textContent.trim() === name));
const account = {
  netease: '.m-tophead .head img, .m-tophead a.head, .m-tophead a[href*="/user/home?id="]',
  qq: '.mod_top_login .top_login__cover, .mod_top_login .top_login__pic, .mod_top_login a.top_login__link img',
  kugou: '._userinfoBox'
}[A.provider];
const button = {netease: '.m-tophead a.link', qq: 'a.top_login__link', kugou: '._login'}[A.provider];
const picture = pick(account);
const out = !!pick(button, '登录');
const box = !!pick('.login-box-tit__item');
if (picture && !out && !box && (picture.tagName !== 'IMG' || picture.naturalWidth > 0)) return {signed: true};
// Open the dialog once, so that the user need not look for it.
if (A.help && out && !box && !window.__paperAsked) { window.__paperAsked = true; pick(button, '登录').click(); }
return {signed: false, known: out};
