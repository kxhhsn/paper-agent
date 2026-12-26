'use strict';
// Cities with their weather, and the services it comes from.

const skyIcons = {
  clear: 'Sun', partly: 'CloudSun', clouds: 'Cloud', overcast: 'Cloudy', fog: 'CloudFog', showers: 'CloudDrizzle', rain: 'CloudRain',
  heavy_rain: 'CloudRainWind', sleet: 'CloudHail', snow: 'CloudSnow', thunder: 'CloudLightning',
};
let foundPlaces = [];
const degrees = value => value == null ? '--' : Math.round(value) + '°';
const skyIcon = (sky, night = false) =>
  icon(night && sky === 'clear' ? 'Moon' : night && sky === 'partly' ? 'CloudMoon' : skyIcons[sky] || 'Cloud');

pages.weather = {
  title: '天气', subtitle: '城市与天气数据源',
  draw: () => layout(
    card('城市', `<form class="line" data-submit="find-city">
        <input name="q" placeholder="搜索城市或区县，例如 杭州" maxlength="40" autocomplete="off">
        <button class="primary">${icon('Search')}搜索</button></form><div id="city-results"></div><div id="cities"></div>`,
    {name: 'MapPin', hint: '第一个为默认城市，用于首页、时钟页和未指明城市的提问'}),
    card('数据源', '<div id="weather-sources" class="flow"></div><div class="note" id="weather-note"></div>',
      {name: 'Database', hint: '首选数据源无响应时自动切换到备用', side: sourceTest('weather')})),
  enter() { loadSources(); },
  update() {
    put('#cities', sortable('city', state.config.cities, (city, i) => this.city(city, i), city => city, 'cities'));
    put('#weather-sources', sourceList('weather'));
    put('#weather-note', sourceStandIn('weather') + '地点数据来自 OpenStreetMap 贡献者与 Open-Meteo。');
  },
  city(city, i) {
    const {data: d, error} = state.weather[city] || {}, title = `<strong>${esc(city)}</strong>${i ? '' : ' <span class="badge">默认</span>'}`;
    const remove = small('Trash2', '移除', 'city-remove', `data-i="${i}" ${state.config.cities.length > 1 ? '' : 'disabled'}`);
    const head = (sign, tone, text) => `<div class="line"><span class="row-icon now-icon ${tone}">${sign}</span>${text}${remove}</div>`;
    if (!d) {
      return `<div class="city">${head(icon('MapPin'), '', `<span class="grow">${title}
        <small class="${error ? 'bad' : ''}">${esc(error || '正在获取…')}</small></span>`)}</div>`;
    }
    const where = [d.condition, d.region, d.country === '中国' ? '' : d.country].filter(Boolean).join(' · ');
    const today = Math.max(0, d.days.findIndex(x => x.date >= d.updated_at.slice(0, 10)));
    const name = (day, n) => ['今天', '明天', '后天'][n] || '周' + '日一二三四五六'[new Date(day.date + 'T12:00').getDay()];
    const days = d.days.slice(today, today + 7).map((day, n) => `<div><b>${name(day, n)}</b>${skyIcon(day.sky)}${esc(day.condition)}
      <br>${degrees(day.low)} / ${degrees(day.high)}<small>${day.rain == null ? '' : `降水 ${Math.round(day.rain)}%`}</small></div>`);
    const facts = [`体感 ${degrees(d.feelslike_c)}`, `湿度 ${Math.round(d.humidity_pct)}%`, `风速 ${Math.round(d.wind_kph)} km/h`,
      `${esc(d.source)} · ${esc(d.updated_at.slice(5))}`];
    return `<div class="city">${head(skyIcon(d.sky, !d.is_day), 'blue', `<span class="degrees">${degrees(d.temp_c)}</span>
        <span class="grow">${title}<small>${esc(where)}</small></span>`)}
      <div class="days">${days.join('')}</div>
      <p class="facts">${facts.map(f => `<span>${f}</span>`).join('')}${error ? `<span class="bad">${esc(error)}</span>` : ''}</p></div>`;
  },
};
orders.city = (from, to) => save({cities: moved(state.config.cities, from, to)}, '');
Object.assign(acts, {
  'city-remove': el => save({cities: without(state.config.cities, +el.dataset.i)}),
  async 'find-city'(form) {
    const q = form.elements.q.value.trim();
    if (!q) return;
    await busy($('button', form), async () => {
      foundPlaces = (await get('/api/places?q=' + encodeURIComponent(q))).places;
      const row = (p, i) => `<li><button data-act="add-city" data-i="${i}">${icon('Plus')}<span class="grow"><strong>${esc(p.name)}</strong>
        <small>${esc([p.region, p.country].filter(Boolean).join(' · '))}</small></span></button></li>`;
      put('#city-results', foundPlaces.length ? `<ul class="rows found">${foundPlaces.map(row).join('')}</ul>`
        : empty('没有匹配结果，请加上省份或使用全称。'));
    });
  },
  async 'add-city'(el) {
    const answer = await post('/api/places', foundPlaces[+el.dataset.i]);
    state.config = answer.config;
    $('[data-submit=find-city]').reset();
    put('#city-results', '');
    drawPage(); toast('已添加');
  },
});
