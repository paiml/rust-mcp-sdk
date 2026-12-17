//! Parses a submitted script into a syntax tree that is safe to recurse over.
//!
//! The parser, the validator, the compiler and the evaluator all recurse, so a
//! script that nests deeply enough would overflow the stack and abort the
//! process. The parser runs on a stack sized for the script, and a tree that
//! nests too deeply never leaves this module.

use crate::parser_stack;
use swc_common::SourceFile;
use swc_ecma_ast::{EsVersion, Expr, Module, Pat, Stmt};
use swc_ecma_parser::{lexer::Lexer, Parser, StringInput, Syntax};
use swc_ecma_visit::{Visit, VisitWith};

/// Deepest chain of nested expressions, patterns and statements a script may contain.
const MAX_DEPTH: usize = 200;

/// Why a script was not turned into a syntax tree.
pub(crate) enum ParseFailure {
    /// The parser's own message, which may quote the script.
    Syntax(String),
    /// The script nests deeper than [`MAX_DEPTH`].
    TooDeep,
}

/// The refusal shown for [`ParseFailure::TooDeep`].
pub(crate) const TOO_DEEP: &str = "Code nests expressions too deeply (max: 200)";

/// Parse a script, refusing one that nests too deeply.
pub(crate) fn parse(source: &SourceFile) -> Result<Module, ParseFailure> {
    // The tree of a refused script is dropped in here too.
    parser_stack::sized_for(&source.src, || {
        let lexer = Lexer::new(
            Syntax::Es(Default::default()),
            EsVersion::Es2022,
            StringInput::from(source),
            None,
        );
        let module = Parser::new_from(lexer).parse_module().map_err(|e| {
            ParseFailure::Syntax(format!("JavaScript parse error: {:?}", e.into_kind()))
        })?;
        if exceeds_limit(&module) {
            return Err(ParseFailure::TooDeep);
        }
        Ok(module)
    })
}

/// Whether `module` nests deeper than the limit. Stops descending at the limit.
fn exceeds_limit(module: &Module) -> bool {
    let mut probe = DepthProbe::default();
    module.visit_with(&mut probe);
    probe.exceeded
}

#[derive(Default)]
struct DepthProbe {
    depth: usize,
    exceeded: bool,
}

impl DepthProbe {
    fn descend<N: VisitWith<Self>>(&mut self, node: &N) {
        if self.exceeded || self.depth == MAX_DEPTH {
            self.exceeded = true;
            return;
        }
        self.depth += 1;
        node.visit_children_with(self);
        self.depth -= 1;
    }
}

impl Visit for DepthProbe {
    fn visit_expr(&mut self, node: &Expr) {
        self.descend(node);
    }

    fn visit_pat(&mut self, node: &Pat) {
        self.descend(node);
    }

    fn visit_stmt(&mut self, node: &Stmt) {
        self.descend(node);
    }
}
