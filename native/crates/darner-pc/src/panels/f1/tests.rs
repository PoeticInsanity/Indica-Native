use super::*;

/// One picture as a PNG file, over a grey that stands for the game.
fn png(path: &Path, output: [u32; 2], pane: &crate::panels::Pane) {
    let [w, h] = output;
    let mut rows = Vec::new();
    for y in 0..h {
        rows.push(0u8);
        for x in 0..w {
            let (px, py) = (x.wrapping_sub(pane.at[0]), y.wrapping_sub(pane.at[1]));
            let texel = if px < pane.size[0] && py < pane.size[1] { pane.texels[(py * pane.size[0] + px) as usize] } else { 0 };
            let under = 96 * (255 - (texel >> 24)) / 255;
            rows.extend([16, 8, 0].map(|at| ((texel >> at & 255) + under).min(255) as u8));
        }
    }
    let crc = |bytes: &[u8]| {
        !bytes.iter().fold(!0u32, |c, &b| (0..8).fold(c ^ u32::from(b), |c, _| if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 }))
    };
    let (a, b) = rows.iter().fold((1u32, 0u32), |(a, b), &v| ((a + u32::from(v)) % 65521, (b + (a + u32::from(v)) % 65521) % 65521));
    let mut packed = vec![0x78, 1];
    let last = rows.chunks(65535).count() - 1;
    for (i, part) in rows.chunks(65535).enumerate() {
        packed.push(u8::from(i == last));
        packed.extend((part.len() as u16).to_le_bytes());
        packed.extend((!(part.len() as u16)).to_le_bytes());
        packed.extend(part);
    }
    packed.extend((b << 16 | a).to_be_bytes());
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    let head = [&w.to_be_bytes()[..], &h.to_be_bytes(), &[8, 2, 0, 0, 0]].concat();
    for (kind, data) in [(b"IHDR", head), (b"IDAT", packed), (b"IEND", Vec::new())] {
        let chunk = [&kind[..], &data].concat();
        file.extend((data.len() as u32).to_be_bytes());
        file.extend(&chunk);
        file.extend(crc(&chunk).to_be_bytes());
    }
    std::fs::write(path, file).unwrap();
}

#[test]
fn the_menu_draws_from_the_shared_purple_haze_palette() {
    use overlay::dfont::theme as t;
    let shared = crate::panels::theme::BG;
    assert_eq!(t::BG, crate::panels::theme::rgb(shared));
    assert_eq!(t::ROW_HI, crate::panels::theme::rgb(crate::panels::theme::ROW_HI));
    assert_eq!(t::PINK, crate::panels::theme::rgb(crate::panels::theme::PINK));
    assert_eq!(t::CYAN, crate::panels::theme::rgb(crate::panels::theme::CYAN));
    assert_eq!(t::TEXT, crate::panels::theme::rgb(crate::panels::theme::TEXT));
    assert_eq!(t::LABEL, crate::panels::theme::rgb(crate::panels::theme::LABEL));
    assert_eq!(t::MUTED, crate::panels::theme::rgb(crate::panels::theme::MUTED));
    assert_eq!(t::MENU_BG, crate::panels::theme::rgb(crate::panels::theme::MENU_BG));
    assert_eq!(crate::panels::theme::menu_title(), "INDICA NATIVE  -  F10");
    assert_eq!(crate::panels::theme::tools_title(), "INDICA NATIVE TOOLS");
}

#[test]
fn trainer_choice_is_ui_only_and_points_at_native_in_n3() {
    let status = trainer_choice::status(None);
    assert_eq!((status.preferred.as_str(), status.active.as_str(), status.kerosene_available), ("kerosene", "native", false));
    let native = trainer_choice::status(Some("native"));
    assert_eq!((native.preferred, native.active), (trainer_choice::TrainerChoice::Native, trainer_choice::TrainerChoice::Native));
    let off = trainer_choice::status(Some("off"));
    assert_eq!((off.preferred, off.active), (trainer_choice::TrainerChoice::Off, trainer_choice::TrainerChoice::Off));
    // The notice keys are covered by all 12 catalogs (i18n completeness test); conflict notices remain visible.
    assert_eq!(trainer_choice::shared_note_keys().len(), 5);
}

#[test]
fn trainer_choice_locales_are_valid_utf8_translations_without_ascii_substitution() {
    const TAGS: [&str; 12] = ["cs", "de", "en", "es", "fr", "it", "pl", "pt-BR", "ru", "tr", "zh-CN", "zh-TW"];
    const KEYS: [&str; 16] = [
        "trainer.choice.about",
        "trainer.choice.conflict.f4",
        "trainer.choice.conflict.hotkeys",
        "trainer.choice.conflict.truekeys",
        "trainer.choice.conflict.ws",
        "trainer.choice.kerosene",
        "trainer.choice.label",
        "trainer.choice.native",
        "trainer.choice.note.kerosene",
        "trainer.choice.note.native",
        "trainer.choice.note.off",
        "trainer.choice.note.restart",
        "trainer.choice.off",
        "trainer.choice.tag.kerosene",
        "trainer.choice.tag.native",
        "trainer.choice.tag.off",
    ];
    const PRODUCT_NAMES: [&str; 2] = ["trainer.choice.kerosene", "trainer.choice.native"];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../locales");
    for tag in TAGS {
        let path = root.join(format!("{tag}.json"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut found = std::collections::BTreeMap::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with("\"trainer.choice.") {
                continue;
            }
            let (key_json, rest) = trimmed.split_once(": ").expect("trainer.choice key/value line");
            let key = key_json.strip_prefix('"').and_then(|k| k.strip_suffix('"')).expect("quoted key");
            assert!(KEYS.contains(&key), "{tag}: unexpected key {key}");
            let rest = rest.strip_suffix(',').unwrap_or(rest);
            let value = rest.strip_prefix('"').and_then(|v| v.strip_suffix('"')).expect("quoted value");
            assert!(found.insert(key, value).is_none(), "{tag}: duplicate key {key}");
            assert!(!value.is_empty(), "{tag}: empty value for {key}");
            assert!(!value.contains('?') && !value.contains('\u{FFFD}'), "{tag}: corrupted substitution in {key}: {value}");
        }
        assert_eq!(found.len(), KEYS.len(), "{tag}: missing trainer.choice keys");
        if tag != "en" {
            let about = *found.get("trainer.choice.about").expect("about");
            assert!(about.chars().any(|c| !c.is_ascii()), "{tag}: about must be a real non-English translation");
            let non_ascii = KEYS.iter().filter(|&&key| !PRODUCT_NAMES.contains(&key) && found.get(key).is_some_and(|value| value.chars().any(|c| !c.is_ascii()))).count();
            assert!(non_ascii >= 6, "{tag}: expected non-ASCII translated text, got {non_ascii}");
        }
    }
}

#[test]
fn the_pacing_row_shows_what_the_variable_makes_the_program_do() {
    let row = &extra::STARTS[extra::start("fg_backend").unwrap()];
    let shows = |variable, kept| row.values[extra::shown_of(row, variable, kept)].0;
    assert_eq!(["ngx", "darner", "sl", "Streamline"].map(|v| shows(Some(v), 0)), ["darner", "darner", "streamline", "streamline"]);
    // Whatever else is said there leaves it to the program, also over what is kept.
    assert_eq!(["auto", "x"].map(|v| shows(Some(v), 2)), ["auto", "auto"]);
    assert_eq!([0, 1, 2].map(|kept| shows(None, kept)), ["auto", "darner", "streamline"]);
}

/// Nothing chosen is DLSS here, and nothing else.
#[test]
fn who_generates_frames_is_in_the_simple_view() {
    use super::look::simple;
    assert!(simple("frame_generator") && simple("frame_generation") && !simple("fsr4_int8"));
}

#[test]
fn the_help_names_only_what_makes_pictures_here() {
    for key in ["upscaler", "frame_generation", "frame_generator"] {
        let def = SETTINGS.iter().find(|def| def.key == key).unwrap();
        for text in [menu::setting_about(def), def.about] {
            assert!(text.contains("DLSS") && !text.contains("MVFG") && !text.contains("DittoSR"), "{key}: {text}");
        }
    }
}

#[test]
fn the_frame_generator_by_itself_is_named() {
    i18n::initialize(Some("en"));
    let opt = |key| Opt { def: SETTINGS.iter().find(|def| def.key == key).unwrap(), wanted: None, running: None, title: None, env: None, ready: true };
    let text = opt("frame_generator").display_text(None).to_lowercase();
    assert!(text.contains("dlss") && !text.contains("fsr"), "{text}");
    assert!(opt("upscaler").display_text(None).to_lowercase().contains("fsr"));
    assert_eq!(opt("frame_generation").def.target.layer_default(), Some("off"));
}

/// (Part of the test below: the menu is open.)
fn words_of_an_input_method_reach_the_search(panels: &mut crate::panels::Panels) {
    use crate::panels::Event;
    let option = |key: &str| state().as_ref().unwrap().opts.iter().position(|o| o.def.key == key).unwrap();
    let language = option("language");
    let speak = |tag| {
        let choice = SETTINGS[language].choices.iter().position(|c| c.text == tag);
        menu::change(state().as_mut().unwrap(), language, choice);
        assert_eq!(i18n::language(), tag);
    };
    let mut hears = |event| panels.turn(Some(event), std::time::Instant::now());
    let words = |text: &str| Event::Text(text.into());
    let box_has = || look::searched(state().as_ref().unwrap());
    let found = || look::found(state().as_ref().unwrap());

    speak("zh-CN");
    let name = menu::setting_label(&SETTINGS[option("crowd_density")]).to_owned();
    assert!(!name.is_ascii(), "{name}");
    // Nobody asked for words: the window's input method stays away, and what comes all the same goes nowhere.
    hears(words(&name));
    assert_eq!((box_has(), takes_text()), (None, false));
    hears(Event::Key { vk: 0xBF, down: true });
    hears(Event::Key { vk: 0xBF, down: false });
    assert_eq!((box_has().as_deref(), takes_text()), (Some(""), true));
    // Word by word, as they are finished; a wide space is a space.
    let (first, rest) = name.split_at(name.chars().next().unwrap().len_utf8());
    hears(words(first));
    assert!(found().contains(&name), "{:?}", found());
    hears(words(rest));
    hears(words("\u{3000}"));
    assert_eq!(box_has(), Some(format!("{} ", name.to_lowercase())));
    assert!(found().contains(&name) && found().len() < 6, "{:?}", found());
    // What was typed before the method was done with it comes as plain letters, and finds the English names.
    for _ in 0..32 {
        hears(Event::Key { vk: 0x08, down: true });
        hears(Event::Key { vk: 0x08, down: false });
    }
    assert_eq!(box_has().as_deref(), Some(""));
    hears(words("Crowd"));
    assert!(box_has().as_deref() == Some("crowd") && found().contains(&name), "{:?}", found());
    hears(Event::Key { vk: 0x1B, down: true });
    hears(Event::Key { vk: 0x1B, down: false });
    assert!(box_has().is_none() && !takes_text() && menu_open());
    speak("en");
}

/// (Part of the test below: the menu is open.)
fn the_search_leads_to_the_benchmark(panels: &mut crate::panels::Panels) {
    use crate::panels::Event;
    let mut press = |vk| {
        for down in [true, false] {
            panels.turn(Some(Event::Key { vk, down }), std::time::Instant::now());
        }
    };
    let advisor = || look::tools_open(state().as_ref().unwrap());
    press(0xBF);
    for letter in *b"BENCHMARK" {
        press(letter);
    }
    let found = look::found(state().as_ref().unwrap());
    assert_eq!(found, [i18n::text("look.benchmark.label").to_owned()]);
    assert!(!advisor());
    // Its page is there, and the search box has none of its keys.
    press(0x0D);
    assert!(advisor() && look::searched(state().as_ref().unwrap()).is_none() && !takes_text());
    press(0x1B);
    assert!(!advisor() && menu_open());
}

/// (Part of the test below: the menu is open.) In the middle and at a side.
fn the_logs_zip_is_in_the_simple_footer(output: [u32; 2], pictures: Option<&Path>) {
    use overlay::dmenu::{BarSpot, Hit, hit_at};
    for place in ["middle", "left"] {
        menu::set_value(state().as_mut().unwrap(), "menu_layout", Some(place));
        menu::show(state().as_ref().unwrap());
        let pane = overlay::painted((output[0], output[1])).unwrap();
        if let Some(to) = pictures {
            png(&to.join(format!("footer-{place}.png")), output, &pane);
        }
        let all: Vec<Hit> = (0..pane.size[1]).step_by(6).flat_map(|y| (0..pane.size[0]).step_by(12).map(move |x| (x, y))).filter_map(|(x, y)| hit_at((pane.at[0] + x, pane.at[1] + y))).collect();
        for button in [Hit::Bar(BarSpot::Zip), Hit::More, Hit::Bar(BarSpot::Close), Hit::Bar(BarSpot::Save), Hit::Bar(BarSpot::SaveMore)] {
            assert!(all.contains(&button), "{place}: {button:?}");
        }
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    menu::show(state().as_ref().unwrap());
    overlay::painted((output[0], output[1])).unwrap();
}

/// (Part of the test below: the menu is open.)
fn the_mouse_reaches_the_lines_of_a_list(output: [u32; 2]) {
    use overlay::dmenu::{Hit, hit_at};
    let note = || state().as_ref().unwrap().menu.note.clone();
    let picked = || tools::list_view(state().as_ref().unwrap()).map(|list| list.picked);
    // Where line `n` is: found in the picture, under a heading of its own.
    let line = |n: usize| {
        let pane = overlay::painted((output[0], output[1])).unwrap();
        let points = (0..pane.size[1]).step_by(6).flat_map(|y| (0..pane.size[0]).step_by(40).map(move |x| (x, y)));
        points.map(|(x, y)| (pane.at[0] + x, pane.at[1] + y)).filter_map(hit_at).find(|hit| matches!(hit, Hit::Row { row, .. } if *row == n + 1)).unwrap_or_else(|| panic!("line {n} is nowhere"))
    };
    let click = |n| {
        let hit = line(n);
        look::click(state().as_mut().unwrap(), hit);
    };
    let again = i18n::text("look.import_save.again");
    tools::open_import_of(&["one.zip", "two.zip"]);
    // The first click picks and asks; on another line it asks again.
    click(1);
    assert_eq!((picked(), note().as_deref()), (Some(1), Some(again)));
    click(0);
    assert_eq!((picked(), note().as_deref()), (Some(0), Some(again)));
    // Add-ons the game is not told of are said here, by the name of their row, until it is on.
    let row = extra::start("dlc_owned").unwrap();
    let says = || tools::list_view(state().as_ref().unwrap()).unwrap().about.contains(i18n::text("look.start.dlc_owned.label"));
    assert_eq!(extra::current(state().as_ref().unwrap(), row), 0);
    assert!(says());
    extra::set(state().as_mut().unwrap(), row, 1);
    assert!(!says());
    extra::set(state().as_mut().unwrap(), row, 0);
    // BACK, behind the saves.
    click(2);
    assert_eq!(picked(), None);
    // Without a save the line that says so does nothing.
    tools::open_import_of(&[]);
    click(0);
    assert_eq!(picked(), Some(1));
    click(1);
    assert_eq!(picked(), None);
    // Another tab leaves the list.
    tools::open_import_of(&["one.zip"]);
    look::click(state().as_mut().unwrap(), Hit::Tab(0));
    assert_eq!(picked(), None);
}

/// (The menu and its settings are there once in a program, so all of it is one test.)
#[test]
fn the_menu_opens_changes_what_it_shows_and_closes() {
    // This test drives trainer_choice::set, which updates the global active trainer.
    let _active_guard = crate::optional_mods::TEST_ACTIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let folder = std::env::temp_dir().join(format!("hustler-menu-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("menu_style.ini"), "language = en\n").unwrap();
    let file = folder.join("settings.ini");
    crate::settings::load(file.clone());
    load(file.clone());
    let output = [2560, 1440];
    let press = |what| {
        input_with_state(what, 0, &[]);
        input_with_state(0, 0, &[])
    };
    assert!(!input_with_state(0, 0, &[]) && overlay::painted((output[0], output[1])).is_none());
    assert!(press(TOGGLE) && menu_open());

    tools::list_clicks();

    let pictures = std::env::var_os("DARNER_TEST_PICTURES").map(PathBuf::from);
    for page in 0..12 {
        let pane = overlay::painted((output[0], output[1])).expect("the menu can be painted");
        assert!(pane.texels.iter().any(|t| t >> 24 == 255) && pane.at[0] + pane.size[0] <= output[0] && pane.at[1] + pane.size[1] <= output[1]);
        if let Some(to) = &pictures {
            png(&to.join(format!("menu-{page:02}.png")), output, &pane);
        }
        press(NEXT_PAGE);
    }

    // The approved F10 title must fit the 1280x720 box and both dock layouts without falling back.
    assert!(look::show(state().as_ref().unwrap()), "the F10 menu and title fit 1280x720");
    let small = overlay::painted((1280, 720)).expect("the menu paints at 1280x720");
    assert!(small.at[0] + small.size[0] <= 1280 && small.at[1] + small.size[1] <= 720);
    for dock in ["left", "right"] {
        menu::set_value(state().as_mut().unwrap(), "menu_layout", Some(dock));
        assert!(look::show(state().as_ref().unwrap()), "the F10 menu and title fit the {dock} dock at 1280x720");
        let docked = overlay::painted((1280, 720)).expect("the docked menu paints at 1280x720");
        assert!(docked.at[0] + docked.size[0] <= 1280 && docked.at[1] + docked.size[1] <= 720);
    }
    menu::set_value(state().as_mut().unwrap(), "menu_layout", None);
    assert!(look::show(state().as_ref().unwrap()));

    the_logs_zip_is_in_the_simple_footer(output, pictures.as_deref());

    // A key that goes down and up at once counts once, however long nobody looks.
    let mut panels = crate::panels::Panels::default();
    words_of_an_input_method_reach_the_search(&mut panels);
    the_search_leads_to_the_benchmark(&mut panels);
    the_mouse_reaches_the_lines_of_a_list(output);
    let mut key = |vk, down| panels.turn(Some(crate::panels::Event::Key { vk, down }), std::time::Instant::now());
    let page = || look::page_now(state().as_ref().unwrap());
    let before = page();
    key(0x22, true);
    key(0x22, false);
    assert_eq!(page(), before + 1);
    key(0x21, true);
    key(0x21, false);
    assert_eq!(page(), before);

    // What is chosen in it is in the settings, and in their file.
    let option = |key: &str| state().as_ref().unwrap().opts.iter().position(|o| o.def.key == key).unwrap();
    let kept = || std::fs::read_to_string(&file).unwrap();
    let crowd = option("crowd_density");
    menu::change(state().as_mut().unwrap(), crowd, Some(0));
    let word = SETTINGS[crowd].choices[0].text;
    assert!(kept().contains(&format!("crowd_density = {word}")), "{}", kept());
    let row = extra::start("vignette").unwrap();
    let before = extra::current(state().as_ref().unwrap(), row);
    extra::set(state().as_mut().unwrap(), row, 1 - before);
    assert_eq!(extra::current(state().as_ref().unwrap(), row), 1 - before);
    // Alt+Enter is the window's row: the row says what is on the screen, and the file has it for the next start.
    let row = extra::start("display_mode").unwrap();
    for (whole, shown, line) in [(false, 0, "display_mode = windowed"), (true, 1, "display_mode = borderless")] {
        crate::settings::window_covers(whole);
        assert_eq!(extra::current(state().as_ref().unwrap(), row), shown);
        // (A thread of its own writes it.)
        let there = || std::fs::read_to_string(&file).unwrap_or_default().contains(line);
        let waited = |_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            there()
        };
        assert!(there() || (0..500).any(waited), "{}", kept());
    }
    // The pause menu's "Quit game" opens it with closing the game chosen; opened again it is as ever.
    for quits in [true, false] {
        menu::close(state().as_mut().unwrap());
        if quits {
            asks_to_quit();
        }
        menu::open_now(state().as_mut().unwrap());
        assert_eq!(look::quit_is_chosen(state().as_ref().unwrap()), quits);
    }
    // F7 and the game's own prompt switch the view: the row says so when the menu is opened after that.
    let view = option("first_person");
    for (shown, line) in [(Some(1), "first_person = on"), (Some(0), "first_person = off")] {
        menu::close(state().as_mut().unwrap());
        crate::settings::change_first_person();
        menu::open_now(state().as_mut().unwrap());
        assert_eq!(state().as_ref().unwrap().opts[view].wanted, shown);
        let waited = |_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            kept().contains(line)
        };
        assert!(kept().contains(line) || (0..500).any(waited), "{}", kept());
    }
    // Raw reflections do nothing without Ray Reconstruction, so they take it with them; off, they leave it.
    let [rr, raw] = ["ray_reconstruction", "rr_raw"].map(|key| extra::start(key).unwrap());
    let both = || [rr, raw].map(|row| extra::current(state().as_ref().unwrap(), row));
    assert_eq!(both(), [0, 0]);
    extra::pick(state().as_mut().unwrap(), raw, 1);
    assert_eq!(both(), [1, 1]);
    assert!(kept().contains("ray_reconstruction = on") && kept().contains("rr_raw = on"), "{}", kept());
    extra::pick(state().as_mut().unwrap(), raw, 0);
    assert_eq!(both(), [1, 0]);
    extra::pick(state().as_mut().unwrap(), rr, 0);
    assert_eq!(both(), [0, 0]);
    for (page, row, why) in look::dim_rows(state().as_ref().unwrap()) {
        println!("dim: {page} / {row}: {why}");
    }
    // The words for a changed view: there by themselves, gone at once and at the next start if the player wants none, and there again.
    let words = || [true, false].map(crate::settings::words_for_the_view);
    let notice = extra::start("view_notice").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Start(notice)).is_none());
    let menus = || std::fs::read_to_string(folder.join("menu_style.ini")).unwrap();
    for (key, picks) in [("ultrawide", ["enabled", "disabled"]), ("ultrawide_scale", ["80", "120"])] {
        let i = extra::start(key).unwrap();
        assert!(base::ready::start(key));
        for (j, value) in picks.into_iter().enumerate() {
            extra::set(state().as_mut().unwrap(), i, j + 1);
            assert_eq!(menu_value(&file, key).as_deref(), Some(value));
        }
        extra::set(state().as_mut().unwrap(), i, 0);
        assert_eq!(menu_value(&file, key), None);
        assert_eq!(menu_value(&file, "language").as_deref(), Some("en"));
    }
    base::begin::rows(&file);
    assert_eq!(words(), [Some("First person"), Some("Third person")]);
    extra::set(state().as_mut().unwrap(), notice, 1);
    assert!(words() == [None; 2] && menus().contains("view_notice = 0"), "{}", menus());
    crate::settings::say_the_view(true);
    base::begin::rows(&file);
    assert_eq!(words(), [None; 2]);
    extra::set(state().as_mut().unwrap(), notice, 0);
    assert!(words()[0].is_some());
    base::begin::rows(&file);
    assert!(words()[0].is_some());
    // The window that says the picture waits for shaders stays away if the player wants that, now and at the next start.
    let told = extra::start("building_notice").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Start(told)).is_none() && crate::panels::building::tells());
    extra::set(state().as_mut().unwrap(), told, 1);
    assert!(!crate::panels::building::tells() && menus().contains("building_notice = 0"), "{}", menus());
    crate::panels::building::tell(true);
    base::begin::rows(&file);
    assert!(!crate::panels::building::tells());
    extra::set(state().as_mut().unwrap(), told, 0);
    base::begin::rows(&file);
    assert!(crate::panels::building::tells());
    // F7 changes the view unless the player wants it left alone, now and at the next start.
    let switch = extra::start("view_key").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Start(switch)).is_none() && crate::settings::f7_counts());
    extra::set(state().as_mut().unwrap(), switch, 1);
    assert!(!crate::settings::f7_counts() && menus().contains("view_key = 0"), "{}", menus());
    crate::settings::let_f7(true);
    base::begin::rows(&file);
    assert!(!crate::settings::f7_counts());
    extra::set(state().as_mut().unwrap(), switch, 0);
    base::begin::rows(&file);
    assert!(crate::settings::f7_counts());
    // The language of its texts is chosen in it, and kept.
    let language = option("language");
    let german = SETTINGS[language].choices.iter().position(|c| c.text == "de");
    menu::change(state().as_mut().unwrap(), language, german);
    assert_eq!(i18n::language(), "de");
    assert!(std::fs::read_to_string(folder.join("menu_style.ini")).unwrap().contains("language = de"));
    let english = SETTINGS[language].choices.iter().position(|c| c.text == "en");
    menu::change(state().as_mut().unwrap(), language, english);
    // The trainer's rows are the trainer's.
    let trainer = crate::trainer::action_index("invincible_vehicle").unwrap();
    assert!(base::ready::not_ready(state().as_ref().unwrap(), look::Item::Trainer(trainer)).is_none());
    trainer::set(&file, trainer, true);
    assert!(crate::trainer::is_on(trainer));
    trainer::set(&file, trainer, false);

    // The sentinel Trainer-choice row has three choices, preference persisted in this isolated temp
    // menu_style.ini, labels/tags/notes rendered through the real input action path, and the selected
    // active trainer applied (Native for default/unavailable Kerosene, Off for Off; no plugin/loader call).
    let probe = || look::trainer_choice_ui_probe(state().as_mut().unwrap());
    let first = probe();
    assert_eq!((first.values, first.value.as_str()), ((3, 0), i18n::text("trainer.choice.kerosene")));
    assert_eq!(first.label, i18n::text("trainer.choice.label"));
    assert_eq!(first.choices, ["trainer.choice.kerosene", "trainer.choice.native", "trainer.choice.off"].map(i18n::text).map(str::to_owned));
    for (index, (pref, value_key, tag_key, note_key)) in [
        ("kerosene", "trainer.choice.kerosene", "trainer.choice.tag.kerosene", "trainer.choice.note.kerosene"),
        ("native", "trainer.choice.native", "trainer.choice.tag.native", "trainer.choice.note.native"),
        ("off", "trainer.choice.off", "trainer.choice.tag.off", "trainer.choice.note.off"),
    ]
    .into_iter()
    .enumerate()
    {
        if index == 0 {
            look::act_on(state().as_mut().unwrap(), RESET);
        } else {
            look::act_on(state().as_mut().unwrap(), RIGHT);
        }
        assert_eq!(state().as_ref().unwrap().menu.note.as_deref(), Some(i18n::text(note_key)));
        assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some(pref));
        assert!(menus().contains(&format!("trainer_choice = {pref}")));
        let shown = probe();
        assert_eq!(shown.values, (3, index));
        assert_eq!(shown.label, i18n::text("trainer.choice.label"));
        assert_eq!(shown.value, i18n::text(value_key));
        assert_eq!(shown.choices, ["trainer.choice.kerosene", "trainer.choice.native", "trainer.choice.off"].map(i18n::text).map(str::to_owned));
        assert!(shown.tags.iter().any(|tag| tag.eq_ignore_ascii_case(i18n::text(tag_key))), "tag {tag_key}: {:?}", shown.tags);
        assert!(shown.help_title.eq_ignore_ascii_case(i18n::text("trainer.choice.label")));
        assert!(shown.help_text.starts_with(i18n::text("trainer.choice.about")), "about text was not shown: {:?}", shown.help_text);
        assert!(shown.help_text.contains("worldsmith by worldsmithh"), "trainer credit stays below the Trainer help: {:?}", shown.help_text);
        for key in ["trainer.choice.note.restart", "trainer.choice.conflict.f4", "trainer.choice.conflict.ws", "trainer.choice.conflict.hotkeys", "trainer.choice.conflict.truekeys"] {
            assert!(shown.notes.iter().any(|note| note == i18n::text(key)), "missing note {key}: {:?}", shown.notes);
        }
        assert!(shown.notes.iter().any(|note| note == i18n::text(note_key)));
        // Truthful active backend: Off disables both trainers; unavailable Kerosene stays explicit with Native fallback.
        let (expected_status, expected_active) = if pref == "off" {
            (trainer_choice::TrainerChoice::Off, crate::optional_mods::ActiveTrainer::Off)
        } else {
            (trainer_choice::TrainerChoice::Native, crate::optional_mods::ActiveTrainer::Native)
        };
        assert_eq!(trainer_choice::status(Some(pref)).active, expected_status);
        assert!(!trainer_choice::status(Some(pref)).kerosene_available);
        assert_eq!(crate::optional_mods::active_trainer(), expected_active, "menu selection must update the active trainer");
    }
    // The input path wraps with RIGHT, steps back with LEFT and resets to the default preference with RESET.
    look::act_on(state().as_mut().unwrap(), RIGHT);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("kerosene"));
    let wrapped = probe();
    assert_eq!((wrapped.values, wrapped.value.as_str()), ((3, 0), i18n::text("trainer.choice.kerosene")));
    look::act_on(state().as_mut().unwrap(), LEFT);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("off"));
    let stepped_back = probe();
    assert_eq!((stepped_back.values, stepped_back.value.as_str()), ((3, 2), i18n::text("trainer.choice.off")));
    look::act_on(state().as_mut().unwrap(), RESET);
    assert_eq!(menu_value(&file, "trainer_choice").as_deref(), Some("kerosene"));

    assert!(!press(TOGGLE) && !menu_open() && overlay::painted((output[0], output[1])).is_none());
    // (That the menu is closed is known to the window too.)
    key(0x21, false);
    assert!(!crate::panels::open());
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_small_card_starts_as_the_smaller_console_unless_the_player_chose() {
    let of = |kept: Option<&str>, mib: u64| console_of(kept.map(str::to_owned), mib << 20);
    // (8 GB as Windows says it, a little less, and 6.)
    for small in [8192, 7957, 6144] {
        assert_eq!(of(None, small).as_deref(), Some("series-s"));
        assert_eq!(of(Some("series-x"), small).as_deref(), Some("series-x"));
    }
    assert_eq!(of(None, 10240), None);
    assert_eq!(of(None, 0), None);
    assert_eq!(of(Some("series-s"), 24576).as_deref(), Some("series-s"));
}
