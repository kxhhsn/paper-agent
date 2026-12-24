// Runs before the scripts of the site. A new window could not be seen, so
// its address is kept and opened in the same place.
window.open = function (address) {
  try { top.__paperNext = address ? new URL(address, location.href).href : ''; } catch { /* another site */ }
  return window;
};
// Some players keep their sound out of the page. Remember it, so that somebody
// can go forward in a song. Names must not get in the way of the site's.
{
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    try {
      const known = top.__paperMedia ||= [];
      if (!known.includes(this)) known.push(this);
      if (known.length > 6) known.shift();
    } catch { /* another site */ }
    return play.apply(this, arguments);
  };
}
