//! Scripts that used to panic or abort the process must be refused or run.
#![cfg(feature = "js-runtime")]

use pmcp_code_mode::{
    ExecutionConfig, JavaScriptValidator, MockHttpExecutor, PlanCompiler, PlanExecutor,
};

/// Nests each construct as deeply as the default 10,000 character limit allows.
fn deep_scripts() -> Vec<(&'static str, String)> {
    let fill = |open: &str, middle: &str, close: &str| {
        let n = 9_900 / (open.len() + close.len());
        format!("const x = {}{middle}{};", open.repeat(n), close.repeat(n))
    };
    vec![
        ("member", fill("", "a", ".b")),
        ("method chain", fill("", "a", ".at(0)[0]")),
        ("not", fill("!", "a", "")),
        ("sum", fill("", "a", "+a")),
        ("parens", fill("(", "a", ")")),
        ("array", fill("[", "a", "]")),
        ("object", fill("{a:", "a", "}")),
        ("template", fill("`${", "a", "}`")),
        ("conditional", fill("a?a:", "a", "")),
        ("arrow", fill("a=>", "a", "")),
        ("call", fill("a(", "a", ")")),
        ("await", fill("await ", "a", "")),
        (
            "if",
            format!("{}{}", "if(a){".repeat(1_400), "}".repeat(1_400)),
        ),
        ("bare if", format!("{};", "if(a)".repeat(1_900))),
        // Patterns nest without an expression or a statement in between.
        ("array pattern", deep_pattern("[", "]")),
        ("object pattern", deep_pattern("{a:", "}")),
        (
            "parameter pattern",
            format!(
                "const f = ({}a{}) => a;",
                "[".repeat(4_900),
                "]".repeat(4_900)
            ),
        ),
        (
            "assignment pattern",
            format!("{}a{} = b;", "[".repeat(4_900), "]".repeat(4_900)),
        ),
        ("optional chain", fill("", "a", "?.b")),
        ("new", fill("new ", "a", "")),
        ("function", fill("function(){return ", "a", "}")),
        ("class", fill("class{b=", "a", "}")),
        ("labels", format!("{}a;", "b:".repeat(4_900))),
    ]
}

fn deep_pattern(open: &str, close: &str) -> String {
    let n = 9_900 / (open.len() + close.len());
    format!("const {}a{} = b;", open.repeat(n), close.repeat(n))
}

/// Runs `f` on a 2 MiB stack, the size a tokio worker has.
fn on_worker_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .expect("must not panic");
}

#[test]
fn deeply_nested_scripts_are_refused() {
    for (name, code) in deep_scripts() {
        println!("{name}");
        on_worker_stack(move || {
            assert!(
                JavaScriptValidator::default().validate(&code).is_err(),
                "validator accepted {name}"
            );
            assert!(
                PlanCompiler::new().compile_code(&code).is_err(),
                "compiler accepted {name}"
            );
        });
    }
}

#[test]
fn ordinary_nesting_is_accepted() {
    let code = format!("const x = 'a'{};\nreturn x;", " + 'a'".repeat(150));
    on_worker_stack(move || {
        PlanCompiler::new().compile_code(&code).expect("compiles");
    });
}

#[test]
fn an_empty_template_literal_compiles() {
    PlanCompiler::new()
        .compile_code("const x = ``;\nreturn x;")
        .expect("compiles");
}

#[test]
fn a_non_ascii_returns_annotation_is_read() {
    JavaScriptValidator::default()
        .validate("// @returns {éé}\nreturn 1;")
        .expect("validates");
}

/// The deepest scripts that still compile also run on a worker's stack.
#[test]
fn scripts_at_the_nesting_limit_run() {
    let forms: [(&str, &str, &str, &str); 10] = [
        ("sum", "", "a", "+a"),
        ("member", "", "a", "?.b"),
        ("not", "!", "a", ""),
        ("parens", "(", "a", ")"),
        ("array", "[", "a", "]"),
        ("object", "{a:", "a", "}"),
        ("template", "`${", "a", "}`"),
        ("conditional", "a?a:", "a", ""),
        ("call", "[a].map(b=>", "a", ")"),
        ("if", "if(a){", "a;", "}"),
    ];
    for (name, open, middle, close) in forms {
        on_worker_stack(move || {
            let script = |n: usize| {
                let nested = format!("{}{middle}{}", open.repeat(n), close.repeat(n));
                match name {
                    "if" => format!("const a = 1;{nested}return a;"),
                    _ => format!("const a = 1;const x = {nested};return a;"),
                }
            };
            let plan = (1..=200)
                .rev()
                .find_map(|n| Some((n, PlanCompiler::new().compile_code(&script(n)).ok()?)));
            let (n, plan) = plan.unwrap_or_else(|| panic!("{name} never compiles"));
            println!("{name}: {n}");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let http = MockHttpExecutor::new_dry_run();
            let mut executor = PlanExecutor::new(http, ExecutionConfig::default());
            // A script may fail; it may not overflow the stack.
            let _ = runtime.block_on(executor.execute(&plan));
        });
    }
}
