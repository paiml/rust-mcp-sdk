//! Deeply nested GraphQL and SQL must not abort the process that validates it.
#![cfg(feature = "sql-code-mode")]

use pmcp_code_mode::{GraphQLValidator, SqlValidator};

/// Nests a construct as deeply as the default 10,000 character limit allows.
fn fill(before: &str, open: &str, middle: &str, close: &str) -> String {
    let n = 9_900 / (open.len() + close.len());
    format!("{before}{}{middle}{}", open.repeat(n), close.repeat(n))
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
fn deeply_nested_queries_do_not_crash() {
    for (name, query) in [
        ("selection", fill("", "{a", "", "}")),
        ("list value", fill("{a(b:", "[", "1", "]") + ")}"),
        ("object value", fill("{a(b:", "{c:", "1", "}") + ")}"),
        ("list type", fill("query q($a:", "[", "Int", "]") + "){a}"),
        ("fragments", fill("", "{...on A", "{a}", "}")),
    ] {
        println!("graphql {name}");
        on_worker_stack(move || {
            let _ = GraphQLValidator::default().validate(&query);
        });
    }
    for (name, sql) in [
        ("sum", fill("SELECT 1", "", "", "+1")),
        ("and", fill("SELECT * FROM t WHERE a", "", "", " AND a")),
        ("not", fill("SELECT ", "NOT ", "a", "")),
        ("minus", fill("SELECT ", "- ", "1", "")),
        ("parentheses", fill("SELECT ", "(", "1", ")")),
        ("subquery", fill("", "SELECT(", "SELECT 1", ")")),
        ("union", fill("SELECT 1", "", "", " UNION SELECT 1")),
        ("case", fill("SELECT ", "CASE WHEN a THEN ", "a", " END")),
        ("cast", fill("SELECT a", "", "", "::int")),
        ("index", fill("SELECT a", "", "", "[1]")),
        ("is null", fill("SELECT a", "", "", " IS NULL")),
        ("join", fill("SELECT * FROM ", "(", "a", ")")),
        (
            "array type",
            fill("SELECT CAST(a AS INT", "", "", "[]") + ")",
        ),
        (
            "type",
            fill("SELECT CAST(a AS ", "ARRAY<", "INT", ">") + ")",
        ),
    ] {
        println!("sql {name}");
        on_worker_stack(move || {
            let _ = SqlValidator::new().validate(&sql);
        });
    }
}
