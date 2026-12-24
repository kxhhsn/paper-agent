//! Draws every page with sample data: `cargo run --example screens -- <folder>`.

use std::sync::Arc;
use std::time::Instant;

use paper_agent::render::canvas::Gray;
use paper_agent::render::pages::Renderer;
use paper_agent::render::scene::*;

fn save(gray: &Gray, path: &std::path::Path) {
    let image = image::GrayImage::from_raw(gray.w as u32, gray.h as u32, gray.px.clone()).unwrap();
    image.save(path).unwrap();
}

fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "target/screens".into()));
    std::fs::create_dir_all(&out).unwrap();
    let started = Instant::now();
    let mut renderer = Renderer::default();
    println!("fonts ready in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    let clock = Clock { month: 12, day: 17, weekday: 3, hour: 9, minute: 30 };
    let now = |sky, night, label: &str, temp: f64| Weather {
        city: "上海".into(),
        several: true,
        status: "观测 09:15".into(),
        temp: Some(temp),
        high: Some(21.0),
        low: Some(13.0),
        label: label.into(),
        sky,
        night,
        feels: Some(17.0),
        humidity: Some(62.0),
        wind: Some(11.0),
    };
    let weather = |sky, night, label: &str, temp: f64| Scene::Weather(now(sky, night, label, temp));
    let start = 1_765_848_600.0;
    let points = (0..145)
        .map(|i| {
            let x = i as f64;
            Point {
                time: start + x * 600.0,
                price: 600.0 + 8.0 * (x / 18.0).sin() + 3.0 * (x / 5.0).sin() + x * 0.06,
                segment: 0,
            }
        })
        .collect::<Vec<_>>();
    let quote = Quote {
        position: (1, 3),
        name: "黄金（示例）".into(),
        price: Some(615.0495),
        unit: "CNY / 元/克".into(),
        change: Some(0.84),
        stamp: "12-17 09:30".into(),
        chart: Chart {
            converted: false,
            session: false,
            stale: false,
            points,
            window: Some(Window { start, end: start + 86400.0, labels: ("12-16 09:30".into(), "12-17 09:30".into()) }),
        },
    };
    let lyrics = ["窗外的风吹过纸页", "屏幕上慢慢亮起一行字", "这是示例歌词", "每一句都会跟着歌声更新"];
    let picture =
        Gray { w: 460, h: 440, px: (0..460 * 440).map(|i| ((i % 460 + i / 460) * 255 / 900) as u8).collect() };
    let tile = |title: &str, artist: &str| (title.to_string(), artist.to_string());
    let row = |name: &str, price: &str, change: f64| (name.to_string(), price.to_string(), Some(change));
    let cards = |cover: Cover| {
        let rows = vec![
            row("上证指数", "3581.58", 0.08),
            row("黄金", "787.53", 0.81),
            row("美元兑人民币", "6.6988", -0.08),
            row("比特币", "47648.06", 0.91),
        ];
        vec![
            Card { name: "行情".into(), body: CardBody::Assets(rows) },
            Card { name: "天气".into(), body: CardBody::Weather(now(Sky::Partly, false, "多云", 18.0)) },
            Card {
                name: "音乐".into(),
                body: CardBody::Music {
                    title: "示例歌曲".into(),
                    artist: "示例歌手".into(),
                    status: "正在播放".into(),
                    cover,
                },
            },
        ]
    };
    let scenes: Vec<(&str, Scene)> = vec![
        ("home", Scene::Home(Home { focus: Some(1), cards: cards(Cover(Some(Arc::new(picture.clone())))) })),
        ("home-two", Scene::Home(Home { focus: None, cards: cards(Cover(None)).split_off(1) })),
        (
            "clock",
            Scene::Clock(ClockPage {
                weather: Some(now(Sky::Partly, false, "多云", 18.0)),
                music: "晴天 · 周杰伦".into(),
            }),
        ),
        ("clock-plain", Scene::Clock(ClockPage { weather: None, music: String::new() })),
        (
            "forecast",
            Scene::Forecast(Forecast {
                city: "上海".into(),
                several: true,
                days: [
                    ("今天", "12/17", "多云", Sky::Partly, 21.0, 13.0, 10.0),
                    ("明天", "12/18", "小雨", Sky::Rain, 17.0, 11.0, 85.0),
                    ("后天", "12/19", "阴", Sky::Overcast, 12.0, 6.0, 30.0),
                    ("周六", "12/20", "雷阵雨伴冰雹", Sky::Thunder, 9.0, -2.0, 100.0),
                    ("周日", "12/21", "晴", Sky::Clear, 10.0, -4.0, 0.0),
                ]
                .map(|(name, date, label, sky, high, low, rain)| ForecastDay {
                    name: name.into(),
                    date: date.into(),
                    label: label.into(),
                    sky,
                    high: Some(high),
                    low: Some(low),
                    rain: Some(rain),
                })
                .to_vec(),
            }),
        ),
        ("weather", weather(Sky::Partly, false, "多云", 18.0)),
        ("weather-rain", weather(Sky::HeavyRain, false, "大到暴雨", -3.2)),
        ("weather-night", weather(Sky::Clear, true, "晴朗", 7.5)),
        ("weather-snow", weather(Sky::Snow, false, "小雪", 0.0)),
        ("weather-thunder", weather(Sky::Thunder, false, "雷阵雨", 28.6)),
        ("weather-overcast", weather(Sky::Overcast, false, "阴", 15.0)),
        ("weather-fog", weather(Sky::Fog, false, "雾", 9.0)),
        ("assets", Scene::Assets(Assets::Quote(Box::new(quote)))),
        (
            "music",
            Scene::Music(Music {
                status: "正在播放 · 本地".into(),
                title: "示例歌曲".into(),
                artist: "示例歌手".into(),
                lines: lyrics.iter().enumerate().map(|(i, l)| (l.to_string(), i == 2)).collect(),
                error: String::new(),
                playing: true,
                cover: Cover(None),
            }),
        ),
        (
            "list",
            Scene::List(List {
                tabs: vec!["本地音乐", "网络电台", "音乐服务器", "网易云", "QQ 音乐", "酷狗"],
                tab: 0,
                rows: vec![
                    tile("童年", "示例歌手 · 示例专辑"),
                    tile("示例歌曲", "示例歌手"),
                    tile("一首名字特别特别长的示例歌曲", "示例歌手"),
                    tile("Honor", ""),
                ],
                selected: 1,
                place: (2, 128),
                message: String::new(),
                cover: Cover(None),
            }),
        ),
        (
            "talk",
            Scene::Talk(Talk {
                title: "正在回答",
                user: "今天上海的天气怎么样？".into(),
                reply: "上海现在多云，气温十八摄氏度，体感十七摄氏度，湿度百分之六十二。".into(),
            }),
        ),
    ];
    for (name, scene) in scenes {
        let volume = (name == "home").then_some(Volume { percent: 45, muted: false });
        let keys = Keys { menu: "菜单".into(), source: "TV".into(), arrows: true };
        let frame = Frame { clock, scene, volume: None, jump: None, keys, battery: Some(86) };
        let cold = Instant::now();
        let image = renderer.draw(&frame);
        let cold = cold.elapsed();
        let warm = Instant::now();
        for _ in 0..50 {
            renderer.draw(&frame);
        }
        println!(
            "{name:16} first {:6.2} ms, then {:6.3} ms",
            cold.as_secs_f64() * 1e3,
            warm.elapsed().as_secs_f64() * 20.0
        );
        save(&image, &out.join(format!("{name}.png")));
        if volume.is_some() {
            save(&renderer.draw(&Frame { volume, ..frame }), &out.join("volume.png"));
        }
    }
}
