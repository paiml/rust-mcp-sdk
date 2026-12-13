//! G-130-R3-01/02 (130-25, 130-26): the host environment (width, direction, theme, locale) reaches the widget.

use super::*;

/// The probe widget's root, and its ready selector: the probe reports its
/// width, direction, language, theme and locale as data attributes and sets
/// `data-rendered` once the bridge has handed it a theme.
const PROBE_ROOT: &str = r#"[data-testid="probe"]"#;
const PROBE_READY: &str = r#"[data-testid="probe"][data-rendered]"#;

/// Render the probe widget with an empty synthetic result.
async fn open_probe(driver: &mut ChromeUiDriver) {
    driver
        .open_synthetic(
            &synthetic(
                "ui://app/probe",
                json!({}),
                SyntheticDelivery::Result(json!({"structuredContent": {}})),
            ),
            PROBE_READY,
        )
        .await
        .expect("open the probe widget");
}

/// The probe's `attr` once it equals `want` (or the last value read).
async fn wait_probe(driver: &mut ChromeUiDriver, attr: &str, want: &str) -> Value {
    let deadline = Instant::now() + POLL_TIMEOUT;
    loop {
        let value = driver
            .attr(PROBE_ROOT, attr)
            .await
            .expect("read a probe attribute");
        if value == json!(want) || Instant::now() >= deadline {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The host context of the CURRENT widget document's `ui/initialize` answer,
/// read from the host's bridge log (`null` when there is none).
async fn init_host_context(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             const hits = a.since(0).entries.filter((e) => !e.incoming && e.epoch === ep \
             && e.raw && e.raw.result && e.raw.result.hostContext); \
             return hits.length ? hits[hits.length - 1].raw.result.hostContext : null; })()",
        )
        .await
        .expect("read the initialize host context")
}

/// The `containerDimensions` of every host-to-widget message of the CURRENT
/// widget document whose params carry one (the host-context changes).
async fn sent_container_dimensions(driver: &ChromeUiDriver) -> Vec<Value> {
    let v = driver
        .host_eval(
            "(() => { const a = window.previewRuntime.automation; const ep = a.epoch(); \
             return a.since(0).entries.filter((e) => !e.incoming && e.epoch === ep \
             && e.raw && e.raw.params && e.raw.params.containerDimensions) \
             .map((e) => e.raw.params.containerDimensions); })()",
        )
        .await
        .expect("read the host-context changes");
    v.as_array().cloned().unwrap_or_default()
}

/// G-130-R3-01 (130-25): a stated width sizes the widget frame the way a host
/// constrains its iframe, so the widget's own `innerWidth` is exactly that
/// width; the host context reports it as `containerDimensions`; and a live
/// change resizes the open widget without reloading it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_width_reaches_widget() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    driver
        .set_environment(&width_env(320))
        .await
        .expect("set a 320 px frame");
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "320").await,
        json!("320"),
        "the widget sees a 320 px frame"
    );
    let ctx = init_host_context(&driver).await;
    assert_eq!(
        ctx["containerDimensions"],
        json!({"width": 320}),
        "ui/initialize reports the width: {ctx:#}"
    );

    let epoch = host_epoch(&driver).await;
    driver
        .set_environment(&width_env(390))
        .await
        .expect("set a 390 px frame");
    assert_eq!(
        wait_probe(&mut driver, "data-width", "390").await,
        json!("390"),
        "the open widget is resized live"
    );
    let dims = sent_container_dimensions(&driver).await;
    assert!(
        dims.iter().any(|d| d["width"] == json!(390)),
        "a host-context change carries the new width: {dims:?}"
    );
    assert_eq!(host_epoch(&driver).await, epoch, "no reload");
    close_checked(driver).await;
}

/// G-130-R3-01 (130-25): with no environment set, the frame has no inline
/// size, the widget fills the container, and the host context has exactly the
/// keys it had at 8770ffde (no `containerDimensions`) and the document no `dir`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_default_leaves_frame_and_host_context_unchanged() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    open_probe(&mut driver).await;
    let style = driver
        .host_eval(
            "(() => { const f = document.getElementById('widget-frame'); \
             return [f.style.width, f.style.height]; })()",
        )
        .await
        .expect("read the frame style");
    assert_eq!(style, json!(["", ""]), "no inline frame size");
    let ctx = init_host_context(&driver).await;
    let mut keys: Vec<&str> = ctx
        .as_object()
        .unwrap_or_else(|| panic!("an initialize host context: {ctx:#}"))
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "displayMode",
            "locale",
            "styles",
            "theme",
            "toolInput",
            "toolOutput",
            "toolResponseMetadata"
        ],
        "the host context keys are unchanged: {ctx:#}"
    );
    assert!(sent_container_dimensions(&driver).await.is_empty());
    let width = driver
        .attr(PROBE_ROOT, "data-width")
        .await
        .expect("read data-width");
    let width: u32 = width
        .as_str()
        .and_then(|w| w.parse().ok())
        .unwrap_or_else(|| panic!("a numeric data-width, got {width}"));
    println!("unsized probe innerWidth: {width}");
    assert!(width > 320, "the widget fills the container: {width}");
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-dir")
            .await
            .expect("read data-dir"),
        json!(""),
        "no dir attribute by default"
    );
    close_checked(driver).await;
}

/// G-130-R3-02 (130-25): a theme and a direction reach the widget through the
/// channels a real host uses (the bridge's theme, the document's `dir`), and a
/// live direction change updates the open widget without reloading it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_dir_and_theme_reach_widget() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    driver
        .set_environment(&HostEnvironment {
            theme: Some(mcp_tester::scenario::Theme::Dark),
            dir: Some(mcp_tester::scenario::TextDirection::Rtl),
            ..HostEnvironment::default()
        })
        .await
        .expect("set dark and rtl");
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-theme", "dark").await,
        json!("dark")
    );
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl")
    );

    let epoch = host_epoch(&driver).await;
    driver
        .set_environment(&HostEnvironment {
            dir: Some(mcp_tester::scenario::TextDirection::Ltr),
            ..HostEnvironment::default()
        })
        .await
        .expect("set ltr");
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "ltr").await,
        json!("ltr"),
        "the open widget's direction changes live"
    );
    assert_eq!(host_epoch(&driver).await, epoch, "no reload");
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-theme")
            .await
            .expect("read data-theme"),
        json!("dark"),
        "an absent theme leaves the theme as it is"
    );
    close_checked(driver).await;
}

/// Choose `locale` in the host page's `#locale` control, as a person would,
/// once the page has loaded its config; answers the control's value.
async fn choose_locale(driver: &ChromeUiDriver, locale: &str) -> Value {
    driver
        .host_eval(&format!(
            "(async () => {{ await window.previewRuntime.initDone; \
             const s = document.getElementById('locale'); s.value = {}; \
             s.dispatchEvent(new Event('change')); return s.value; }})()",
            json!(locale)
        ))
        .await
        .expect("choose a locale")
}

/// G-130-R3-02 (130-25): an RTL locale implies `dir="rtl"` on the widget
/// document unless a direction is given explicitly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn environment_rtl_locale_implies_rtl() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    assert_eq!(choose_locale(&driver, "he-IL").await, json!("he-IL"));
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl")
    );
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he-IL").await,
        json!("he-IL")
    );

    driver
        .set_environment(&HostEnvironment {
            dir: Some(mcp_tester::scenario::TextDirection::Ltr),
            ..HostEnvironment::default()
        })
        .await
        .expect("set ltr explicitly");
    assert_eq!(choose_locale(&driver, "he-IL").await, json!("he-IL"));
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he-IL").await,
        json!("he-IL")
    );
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-dir")
            .await
            .expect("read data-dir"),
        json!("ltr"),
        "an explicit direction wins over the locale"
    );
    close_checked(driver).await;
}

/// The value the host page's `#locale` control shows once the page has loaded
/// its config.
async fn locale_control(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(async () => { await window.previewRuntime.initDone; \
             return document.getElementById('locale').value; })()",
        )
        .await
        .expect("read the locale control")
}

/// G-130-R3-01/02 (130-26): a preview CONFIG (what `cargo pmcp preview --width
/// --dir` builds) sizes and orients the widget from the first load, through
/// `/api/config` and the same page code a scenario uses: the widget's
/// `innerWidth` is the width, its document is `dir="rtl"`, and `ui/initialize`
/// reports `containerDimensions`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_config_width_and_dir_reach_widget() {
    let Some(mut driver) = probe_preview_with(PreviewConfig {
        frame_width: Some(320),
        dir: Some(TextDirection::Rtl),
        ..probe_config()
    })
    .await
    else {
        return;
    };
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "320").await,
        json!("320"),
        "the widget sees a 320 px frame"
    );
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl"),
        "the widget document is right to left"
    );
    let ctx = init_host_context(&driver).await;
    assert_eq!(
        ctx["containerDimensions"]["width"],
        json!(320),
        "ui/initialize reports the width: {ctx:#}"
    );
    close_checked(driver).await;
}

/// G-130-R3-02 (130-26): a configured RTL locale (`--locale he`) implies rtl
/// and shows in the locale control even when the control has no option for
/// it; an explicit configured direction wins over the locale.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_config_rtl_locale_implies_rtl() {
    let Some(mut driver) = probe_preview_with(PreviewConfig {
        locale: "he".into(),
        ..probe_config()
    })
    .await
    else {
        return;
    };
    assert_eq!(
        locale_control(&driver).await,
        json!("he"),
        "the locale control shows the configured locale"
    );
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he").await,
        json!("he")
    );
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl"),
        "an RTL locale implies rtl"
    );
    close_checked(driver).await;

    let Some(mut driver) = probe_preview_with(PreviewConfig {
        locale: "he".into(),
        dir: Some(TextDirection::Ltr),
        ..probe_config()
    })
    .await
    else {
        return;
    };
    open_probe(&mut driver).await;
    assert_eq!(
        wait_probe(&mut driver, "data-lang", "he").await,
        json!("he"),
        "positive control: the widget is loaded with the configured locale"
    );
    assert_eq!(
        driver
            .attr(PROBE_ROOT, "data-dir")
            .await
            .expect("read data-dir"),
        json!("ltr"),
        "an explicit direction wins over the locale"
    );
    close_checked(driver).await;
}

/// Choose `value` in the host page's width selector (with `custom` set to
/// `custom` first when given), as a person would.
async fn choose_width(driver: &ChromeUiDriver, value: &str, custom: Option<u32>) {
    let custom = custom.map_or(String::new(), |w| {
        format!("document.getElementById('frame-width-custom').value = '{w}';")
    });
    driver
        .host_eval(&format!(
            "(async () => {{ await window.previewRuntime.initDone; {custom} \
             const s = document.getElementById('frame-width'); s.value = {}; \
             s.dispatchEvent(new Event('change')); return s.value; }})()",
            json!(value)
        ))
        .await
        .expect("choose a width");
}

/// The width selector's value, the custom input's visibility and value, and
/// the active direction buttons.
async fn controls_state(driver: &ChromeUiDriver) -> Value {
    driver
        .host_eval(
            "(() => { const c = document.getElementById('frame-width-custom'); \
             return { width: document.getElementById('frame-width').value, \
             customHidden: c.hidden, custom: c.value, \
             active: Array.from(document.querySelectorAll('.dir-toggle button.active')) \
             .map((b) => b.dataset.dir) }; })()",
        )
        .await
        .expect("read the live controls")
}

/// G-130-R3-01/02 (130-26): the page's width selector and direction toggle
/// change the OPEN widget without reloading it, and a scenario's environment
/// shows in them. The 700 px preset is wider than the default preview area;
/// the frame keeps 700 and the area scrolls (the presets are provisional).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn preview_width_and_dir_controls_update_widget_live() {
    let Some(mut driver) = probe_preview().await else {
        return;
    };
    open_probe(&mut driver).await;
    let epoch = host_epoch(&driver).await;
    let start = controls_state(&driver).await;
    assert_eq!(start["width"], json!("full"), "{start}");
    assert_eq!(
        start["active"],
        json!([]),
        "no direction by default: {start}"
    );

    choose_width(&driver, "390", None).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "390").await,
        json!("390")
    );

    driver
        .host_eval("document.querySelector('.dir-toggle button[data-dir=\"rtl\"]').click()")
        .await
        .expect("click rtl");
    assert_eq!(
        wait_probe(&mut driver, "data-dir", "rtl").await,
        json!("rtl")
    );
    assert_eq!(controls_state(&driver).await["active"], json!(["rtl"]));

    choose_width(&driver, "custom", Some(500)).await;
    assert_eq!(
        wait_probe(&mut driver, "data-width", "500").await,
        json!("500")
    );
    let state = controls_state(&driver).await;
    assert_eq!(state["width"], json!("custom"), "{state}");
    assert_eq!(state["customHidden"], json!(false), "{state}");

    choose_width(&driver, "full", None).await;
    let style = wait_host(
        &driver,
        "document.getElementById('widget-frame').style.width",
        |v| v == &json!(""),
    )
    .await;
    assert_eq!(style, json!(""), "full clears the frame's inline width");

    // A scenario's environment shows in the controls.
    driver
        .set_environment(&width_env(700))
        .await
        .expect("set a 700 px frame");
    assert_eq!(
        wait_probe(&mut driver, "data-width", "700").await,
        json!("700"),
        "the frame keeps 700 px even where the preview area is narrower"
    );
    assert_eq!(controls_state(&driver).await["width"], json!("700"));
    driver
        .set_environment(&width_env(640))
        .await
        .expect("set a 640 px frame");
    let state = controls_state(&driver).await;
    assert_eq!(state["width"], json!("custom"), "{state}");
    assert_eq!(state["custom"], json!("640"), "{state}");

    assert_eq!(host_epoch(&driver).await, epoch, "no reload");
    close_checked(driver).await;
}
