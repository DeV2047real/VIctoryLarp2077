use super::*;

#[test]
fn only_the_web_s_addresses_are_gone_to() {
    for good in ["https://a.b/", "HTTP://a.b", "https://a.b/\u{e9}?q=1"] {
        assert!(web(good), "{good}");
    }
    for bad in ["file:///C:/x", "javascript:alert(1)", "edge://settings", "data:text/html,x", "", "\u{e9}", "https://a\n.b"] {
        assert!(!web(bad), "{bad}");
    }
    assert!(web(&home()));
}

#[test]
fn the_bars_page_has_its_words() {
    let page = bars_page();
    assert!(page.contains("find:\"https://duckduckgo.com/?q=\""));
    assert!(!page.contains("WORDS") && !page.contains("phone.browser_"));
}

#[test]
fn back_closes_what_is_over_the_page_before_the_browser() {
    let mut p = Pad { held: 0, pressed: 0, sticks: [0.0; 4], back_taken: false, back_given: None };
    let t = Instant::now();
    let after = |ms: u64| t + Duration::from_millis(ms);
    assert_eq!(share(&mut p, CLICK, [1.0; 4], false, false, t), Some(Share::All));
    assert_eq!((p.pressed, p.sticks), (0, [0.0; 4]));
    // Still held from opening it: not a click.
    assert_eq!(share(&mut p, CLICK, [0.1, 1.0, 0.0, -1.0], true, false, t), Some(Share::Little { back: false }));
    assert_eq!((p.pressed, p.sticks), (0, [0.0, 1.0, 0.0, -1.0]));
    share(&mut p, 0, [0.0; 4], true, true, t);
    // The keyboard is up: Back is ours to its release, though the keyboard goes meanwhile.
    assert_eq!(share(&mut p, BACK, [0.0; 4], true, true, t), Some(Share::Little { back: false }));
    assert_eq!(p.pressed, BACK);
    assert_eq!(share(&mut p, BACK, [0.0; 4], true, false, t), Some(Share::Little { back: false }));
    share(&mut p, 0, [0.0; 4], true, false, t);
    // Nothing over the page: the title's. The screen still there long after: the pad is given back.
    assert_eq!(share(&mut p, BACK, [0.0; 4], true, false, t), Some(Share::Little { back: true }));
    assert_eq!(share(&mut p, 0, [0.0; 4], true, false, after(1000)), Some(Share::Little { back: false }));
    assert_eq!(share(&mut p, 0, [0.0; 4], true, false, after(1600)), None);
}

/// The whole browser with the program installed here, its pictures written to the folder named by
/// `LARP_BROWSER_TEST`. (Not run by default: it starts a program and goes to the web.)
#[test]
#[ignore = "starts the installed browser and goes to the web"]
fn a_page_is_drawn_and_typed_into() {
    let out = PathBuf::from(std::env::var_os("LARP_BROWSER_TEST").expect("LARP_BROWSER_TEST"));
    let (to, from) = channel();
    let mut b = Browser::new(to);
    FOCUS.store(1, Ordering::Release);
    let start = Instant::now();
    // `turn` without the title's parts: the widget check is the title's.
    let go = |b: &mut Browser, secs: f32, pad: (u32, u32, [f32; 4])| {
        let until = Instant::now() + Duration::from_secs_f32(secs);
        {
            let mut p = lock(&PAD);
            (p.held, p.pressed, p.sticks) = pad;
        }
        while Instant::now() < until {
            if let Ok(e) = from.recv_timeout(Duration::from_millis(7)) {
                b.event(e);
            }
            b.checked = Instant::now();
            b.turn();
        }
        lock(&PAD).held = 0;
    };
    let save = |b: &mut Browser, name: &str| {
        b.compose();
        std::fs::write(out.join(format!("{name}.bgra")), &b.out).unwrap();
        println!("{name} at {:?}: tabs {:?}", start.elapsed(), b.tabs.iter().map(|t| (&t.url, t.back, t.loading)).collect::<Vec<_>>());
    };
    let press = |button: u32| (button, button, [0.0; 4]);
    let none = (0, 0, [0.0; 4]);
    go(&mut b, 6.0, none);
    save(&mut b, "1-home");
    assert!(READY.load(Ordering::Acquire) && b.page().is_some());
    go(&mut b, 0.6, press(FOURTH));
    assert_eq!(OVER.load(Ordering::Acquire), 2);
    b.bars_do("ui.type('en.wikipedia.org/wiki/Miami')");
    go(&mut b, 0.4, press(DOWN));
    save(&mut b, "2-typed");
    go(&mut b, 5.0, press(ENTER));
    assert_eq!(OVER.load(Ordering::Acquire), 0);
    save(&mut b, "3-page");
    assert!(b.page().unwrap().url.contains("wikipedia"));
    go(&mut b, 0.5, (0, 0, [0.4, 0.2, 0.0, -1.0]));
    go(&mut b, 1.0, none);
    save(&mut b, "4-scrolled");
    go(&mut b, 0.7, press(FOURTH));
    b.bars_do("ui.hide()");
    let star = "document.getElementById('star').click()";
    b.bars_do(star);
    go(&mut b, 0.5, none);
    b.bars_do("document.getElementById('new').click()");
    go(&mut b, 5.0, none);
    assert_eq!(b.tabs.len(), 2);
    b.bars_do("document.getElementById('tabs').click()");
    go(&mut b, 0.6, press(DOWN));
    save(&mut b, "5-tabs");
    go(&mut b, 0.6, press(BACK));
    assert_eq!(OVER.load(Ordering::Acquire), 0);
    // The start page's own field, by a click: the keyboard comes up for it.
    if let Some(s) = b.page().map(|t| t.session.clone()) {
        b.evaluate(&s, "document.querySelector('input[name=q],textarea[name=q]')?.focus()");
    }
    b.look = Some(Instant::now());
    go(&mut b, 0.8, none);
    assert_eq!(OVER.load(Ordering::Acquire), 2);
    b.bars_do("ui.type('vice city')");
    go(&mut b, 0.6, none);
    save(&mut b, "6-in-page");
    go(&mut b, 5.0, press(ENTER));
    save(&mut b, "7-found");
    assert_eq!(OVER.load(Ordering::Acquire), 0);
    // A click on a result with the pointer, then the page before by the bumper.
    b.pointer = (200.0, 333.0);
    go(&mut b, 5.0, press(CLICK));
    save(&mut b, "8-clicked");
    assert!(!b.page().unwrap().url.contains("duckduckgo"));
    go(&mut b, 3.0, press(BEFORE));
    assert!(b.page().unwrap().url.contains("vice"));
    b.bars_do("document.getElementById('marks').click()");
    go(&mut b, 0.6, none);
    save(&mut b, "9-bookmarks");
    // Spotify: its page alone, over the whole screen; then the browser again as it was left.
    let web = b.shown[0].clone();
    FOCUS.store(2, Ordering::Release);
    go(&mut b, 9.0, none);
    save(&mut b, "10-spotify");
    assert!(READY.load(Ordering::Acquire) && b.view == (0, HIGH));
    assert_eq!(b.page().map(|t| (t.app, t.url.starts_with(SPOTIFY))), Some((App::Spotify, true)));
    assert_eq!((b.tabs.iter().filter(|t| t.app == App::Web).count(), &b.shown[0]), (2, &web));
    go(&mut b, 4.0, press(FOURTH));
    save(&mut b, "11-spotify-search");
    assert!(b.page().unwrap().url.contains("/search"));
    // Its field, by the keyboard: that is over the page's foot, and the page is under the rest.
    b.pointer = (216.0, 115.0);
    go(&mut b, 1.5, press(CLICK));
    save(&mut b, "12-spotify-keys");
    assert_eq!(OVER.load(Ordering::Acquire), 2);
    b.bars_do("ui.type('miami')");
    go(&mut b, 2.5, none);
    save(&mut b, "12b-spotify-typed");
    b.bars_do("ui.hide()");
    FOCUS.store(0, Ordering::Release);
    go(&mut b, 0.5, none);
    FOCUS.store(1, Ordering::Release);
    go(&mut b, 2.0, none);
    save(&mut b, "13-browser-again");
    assert_eq!((b.view, b.shown(), b.tabs.len()), ((BAR, HIGH - BAR), web.as_str(), 3));
    b.gone();
    FOCUS.store(0, Ordering::Release);
}
