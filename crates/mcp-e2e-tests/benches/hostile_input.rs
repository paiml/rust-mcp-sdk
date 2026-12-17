//! What the checks on client input cost: a script's nesting limit, and a widget
//! name's directory check beside a plain file read.
//!
//! Run with: `cargo bench -p mcp-e2e-tests --bench hostile_input`, or `make perf`.

#[path = "../support/targets.rs"]
mod targets;

use criterion::{criterion_group, criterion_main, Criterion};
use pmcp::server::mcp_apps::WidgetDir;
use pmcp_code_mode::{JavaScriptValidator, SqlValidator};
use std::hint::black_box;

fn scripts(c: &mut Criterion) {
    let validator = JavaScriptValidator::default();
    let mut group = c.benchmark_group("script");
    group.bench_function("validate", |b| {
        b.iter(|| {
            validator
                .validate(black_box(targets::SCRIPT))
                .expect("valid")
        });
    });
    for (form, code) in targets::deep_scripts() {
        group.bench_function(format!("refuse_deep_{form}"), |b| {
            b.iter(|| validator.validate(black_box(&code)).expect_err("too deep"));
        });
    }
    let (sql, deep) = (SqlValidator::new(), targets::deep_query());
    group.bench_function("validate_sql", |b| {
        b.iter(|| sql.validate(black_box(targets::QUERY)).expect("valid"));
    });
    group.bench_function("validate_deep_sql", |b| {
        b.iter(|| sql.validate(black_box(&deep)))
    });
    group.finish();
}

fn widgets(c: &mut Criterion) {
    let files = targets::Widgets::create().expect("widgets");
    let widgets = WidgetDir::new(files.dir());
    let board = files.dir().join("board.html");
    let mut group = c.benchmark_group("widget");
    group.bench_function("plain_read", |b| {
        b.iter(|| std::fs::read_to_string(black_box(&board)).expect("board"));
    });
    group.bench_function("read_widget", |b| {
        b.iter(|| widgets.read_widget(black_box("board")))
    });
    group.bench_function("refuse_outside", |b| {
        b.iter(|| widgets.read_widget(black_box("../secret")));
    });
    group.finish();
}

criterion_group!(benches, scripts, widgets);
criterion_main!(benches);
