'use strict';
// Cities with their weather, and the services it comes from.

const skyIcons = {clear: 'Sun', partly: 'CloudSun', clouds: 'Cloud', overcast: 'Cloudy', fog: 'CloudFog', showers: 'CloudDrizzle', rain: 'CloudRain', heavy_rain: 'CloudRainWind', sleet: 'CloudHail', snow: 'CloudSnow', thunder: 'CloudLightning'};
let foundPlaces = [];
const degrees = value => value == null ? '--' : Math.round(value) + '°';
const skyIcon = (sky, night = false) => icon(night && sky === 'clear' ? 'Moon' : night && sky === 'partly' ? 'CloudMoon' : skyIcons[sky] || 'Cloud');

pages.weather = {
  title: '天气', subtitle: '城市与天气数据源',
  draw: () => layout(
    card('城市', `<form class="line" data-submit="find-city"><input name="q" placeholder="搜索城市或区县，例如 杭州" maxlength="40" autocomplete="off"><button class="primary">${icon('Search')}搜索</button></form><div id="city-results"></div><div id="cities"></div>`,
      {name: 'MapPin', hint: '第一个为默认城市，用于首页、时钟页和未指明城市的提问'}),
    card('数据源', '<div id="weather-sources" class="flow"></div><div class="note" id="weather-note" style="margin-top:12px"></div>', {name: 'Database', hint: '首选数据源无响应时自动切换到备用', side: sourceTest('weather')})),
  enter() { loadSources(); },
  update() {
    const c = state.config;
    put('#cities', c.cities.map((city, i) => {
      const w = state.weather[city] || {}, d = w.data;
      const where = d ? [d.region, d.country === '中国' ? '' : d.country].filter(Boolean).join(' · ') : '';
      const buttons = `<span class="row-buttons">${small('ChevronUp', '上移', 'city-move', `data-i="${i}" data-by="-1" data-key="city-up-${i}" ${i ? '' : 'disabled'}`)}${small('ChevronDown', '下移', 'city-move', `data-i="${i}" data-by="1" data-key="city-down-${i}" ${i < c.cities.length - 1 ? '' : 'disabled'}`)}${small('Trash2', '移除', 'city-remove', `data-i="${i}" ${c.cities.length > 1 ? '' : 'disabled'}`)}</span>`;
      if (!d) return `<div class="city"><div class="line"><span class="row-icon now-icon">${icon('MapPin')}</span><span class="grow"><strong>${esc(city)}</strong><small class="${w.error ? 'bad' : ''}">${esc(w.error || '正在获取…')}</small></span>${buttons}</div></div>`;
      const today = d.days.findIndex(x => x.date >= d.updated_at.slice(0, 10)), days = d.days.slice(Math.max(0, today), Math.max(0, today) + 7);
      const name = (day, n) => n < 3 ? ['今天', '明天', '后天'][n] : '周' + '日一二三四五六'[new Date(day.date + 'T12:00').getDay()];
      return `<div class="city"><div class="line"><span class="row-icon now-icon blue">${skyIcon(d.sky, !d.is_day)}</span>
        <span class="degrees">${degrees(d.temp_c)}</span><span class="grow"><strong>${esc(city)}</strong>${i ? '' : ' <span class="badge">默认</span>'}<small>${esc([d.condition, where].filter(Boolean).join(' · '))}</small></span>${buttons}</div>
        <div class="days">${days.map((day, n) => `<div><b>${name(day, n)}</b>${skyIcon(day.sky)}${esc(day.condition)}<br>${degrees(day.low)} / ${degrees(day.high)}<small>${day.rain == null ? '' : `降水 ${Math.round(day.rain)}%`}</small></div>`).join('')}</div>
        <p class="facts"><span>体感 ${degrees(d.feelslike_c)}</span><span>湿度 ${Math.round(d.humidity_pct)}%</span><span>风速 ${Math.round(d.wind_kph)} km/h</span><span>${esc(d.source)} · ${esc(d.updated_at.slice(5))}</span>${w.error ? `<span class="bad">${esc(w.error)}</span>` : ''}</p></div>`;
    }).join(''));
    put('#weather-sources', sourceList('weather'));
    put('#weather-note', sourceStandIn('weather') + '地点数据来自 OpenStreetMap 贡献者与 Open-Meteo。');
  },
};
Object.assign(acts, {
  'city-move': el => save({cities: moved(state.config.cities, +el.dataset.i, +el.dataset.by)}, ''),
  'city-remove': el => save({cities: without(state.config.cities, +el.dataset.i)}),
  async 'find-city'(form) {
    const q = form.elements.q.value.trim();
    if (!q) return;
    await busy($('button', form), async () => {
      const {places} = await get('/api/places?q=' + encodeURIComponent(q));
      foundPlaces = places;
      put('#city-results', places.length ? `<ul class="rows found">${places.map((p, i) => `<li><button data-act="add-city" data-i="${i}">${icon('Plus')}<span class="grow"><strong>${esc(p.name)}</strong><small>${esc([p.region, p.country].filter(Boolean).join(' · '))}</small></span></button></li>`).join('')}</ul>`
        : empty('没有匹配结果，请加上省份或使用全称。'));
    });
  },
  async 'add-city'(el) {
    const answer = await post('/api/places', foundPlaces[+el.dataset.i]);
    state.config = answer.config;
    $('[data-submit=find-city]').reset(); put('#city-results', '');
    drawPage(); toast('已添加');
  },
});
