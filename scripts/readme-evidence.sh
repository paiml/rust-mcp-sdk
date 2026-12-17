#!/usr/bin/env bash
# Evidence for contracts/readme-v1.yaml: what README.md claims, next to what the
# repository says, as N-Triples. `make readme-contract` judges it with pv.
#
# Usage: readme-evidence.sh <readme> [doctest-log]   N-Triples on stdout
#        readme-evidence.sh --features <readme>      pmcp features the README asks for
#
# The facts come from `cargo metadata` (packages, versions, rust-version,
# features, examples, binaries), src/types/protocol/version.rs (protocol
# versions), the tree (link targets) and the doctest log (Rust blocks).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)

# The features of the `pmcp = { ... features = [...] }` dependency line.
features_of() { grep -oP '^pmcp\s*=\s*\{.*features\s*=\s*\[\K[^]]*' "$1" | tr -d '" ' | head -n 1; }
if [ "${1:-}" = "--features" ]; then features_of "$2"; exit 0; fi

readme=$1 doctests=${2:-/dev/null}
B=https://github.com/paiml/rust-mcp-sdk/readme#
meta=$( { cargo metadata --no-deps --offline --format-version 1 --manifest-path "$root/Cargo.toml"
          cargo metadata --no-deps --offline --format-version 1 --manifest-path "$root/crates/pmcp-package/Cargo.toml"; } \
        | jq -s '[.[].packages[]] | unique_by(.name)')

node() { printf '<%s%s> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <%s%s> .\n' "$B" "$1" "$B" "$2"; }
prop() { local v=${3//\\/\\\\}; printf '<%s%s> <%s%s> "%s" .\n' "$B" "$1" "$B" "$2" "${v//\"/\\\"}"; }
yes_no() { if "$@" >/dev/null 2>&1; then echo yes; else echo no; fi; }
pkg() { jq -e --arg p "$1" ".[] | select(.name == \$p) | $2" <<<"$meta"; }
slug() { tr 'A-Z' 'a-z' <<<"$1" | sed 's/[^a-z0-9 -]//g; s/ /-/g'; }

# The README without the workflow-owned badge block, with each line marked by
# whether it is inside a code fence: "<line>\t<fence info or ->\t<text>".
listing=$(awk '
  /<!-- QUALITY BADGES START -->/ { skip = 1 }
  skip { if (/<!-- QUALITY BADGES END -->/) skip = 0; next }
  /^```/ { if (fence == "") { fence = substr($0, 4); if (fence == "") fence = "untagged"; print NR "\t>" fence "\t" $0; next }
           fence = ""; print NR "\t<\t" $0; next }
  { print NR "\t" (fence == "" ? "-" : fence) "\t" $0 }' "$readme")
prose() { awk -F'\t' '$2 == "-"' <<<"$listing" | cut -f1,3-; }
text() { cut -f1,3- <<<"$listing"; }

# Sections: each heading, keyed by its slug, valued by its line (so that a
# repeated heading is two values, not one collapsed triple).
node sections Sections
while IFS=$'\t' read -r n level title; do
  key=$([ "$level" = "#" ] && echo title || slug "$title")
  prop sections "section/$key" "line $n"
done < <(prose | sed -nE 's/^([0-9]+)\t(#{1,2}) (.*)$/\1\t\2\t\3/p')

# Versions. A crate name or Rust/MSRV followed by a version is a statement,
# compared with the manifest at the precision stated. Any other x.y.z is stale.
names=$(jq -r 'map(.name) | sort_by(-length) | join("|")' <<<"$meta")
stated=$(text | grep -oP "^\d+\t|(?<![\w-])($names)(?:\s*=\s*\{\s*version\s*=\s*\"|\s*=\s*\"|@|\s+v?)\d+\.\d+(?:\.\d+)?(?!\.?\d)|(?:Rust|MSRV)[ -]\d+\.\d+(?:\.\d+)?" \
  | awk '/^[0-9]+\t$/ { n = $1; next } { print n "\t" $0 }')
accounted=""
i=0
while IFS=$'\t' read -r n claim; do
  [ -n "$claim" ] || continue
  i=$((i + 1)); id="version/$n-$i"
  ver=$(grep -oP '\d+\.\d+(?:\.\d+)?$' <<<"$claim")
  name=$(grep -oP '^[\w-]+?(?=\s*=|@|\s|-\d)' <<<"$claim")
  case "$name" in
    Rust|MSRV) name=rust-version; full=$(pkg pmcp .rust_version | tr -d '"' || true) ;;
    *) full=$(pkg "$name" .version | tr -d '"' || true) ;;
  esac
  node "$id" VersionStatement
  prop "$id" crate "$name"
  prop "$id" stated "$ver"
  [ -z "$full" ] || prop "$id" manifest "$(cut -d. -f1-"$(tr -cd . <<<"$ver" | wc -c | awk '{ print $1 + 1 }')" <<<"$full")"
  accounted="$accounted $n:$ver"
done <<<"$stated"
# Other dependencies in a toml block are compared with pmcp's own requirement,
# so that the README asks for the major version of serde, schemars or tokio
# that pmcp is built and tested with.
while IFS=$'\t' read -r n name ver; do
  grep -qxF "$name" <<<"${names//|/$'\n'}" && continue
  i=$((i + 1)); id="version/$n-$i"
  req=$(pkg pmcp "[.dependencies[] | select(.name == \"$name\")] | sort_by([.kind != null, .target != null]) | .[0].req // empty" | tr -d '"^=~ ' || true)
  node "$id" VersionStatement
  prop "$id" crate "$name"
  prop "$id" stated "$ver"
  [ -z "$req" ] || prop "$id" manifest "$(cut -d. -f1-"$(tr -cd . <<<"$ver" | wc -c | awk '{ print $1 + 1 }')" <<<"$req")"
  accounted="$accounted $n:$ver"
done < <(awk -F'\t' '$2 == "toml"' <<<"$listing" | cut -f1,3- \
  | sed -nE 's/^([0-9]+)\t([A-Za-z0-9_-]+) = (\{ *version = )?"([0-9][0-9.]*)".*/\1\t\2\t\4/p')
while IFS=: read -r n ver; do
  [ -n "$ver" ] || continue
  case " $accounted " in *" $n:$ver "*) continue ;; esac
  i=$((i + 1)); node "version/$n-$i" VersionStatement; prop "version/$n-$i" stated "$ver"
done < <(text | awk -F'\t' '{ print $1 ":" $2 }' | grep -oP '^\d+:|(?<![\d.])\d+\.\d+\.\d+(?![\d.])' | awk '/:$/ { n = $0; next } { print n $0 }')

# Protocol versions: every date the README names is one pmcp knows, and the
# latest v1 version and every v2 version are named.
known=$(grep -oP '"\K\d{4}-\d{2}-\d{2}(?=")' "$root/src/types/protocol/version.rs" | sort -u)
latest=$(grep -oP 'LATEST_PROTOCOL_VERSION: &str = "\K[^"]+' "$root/src/types/protocol/version.rs")
v2=$(grep -oP 'pub const PROTOCOL_VERSION_\w+: &str = "\K[^"]+' "$root/src/types/protocol/version.rs")
while IFS=: read -r n date; do
  [ -n "$date" ] || continue
  node "protocol/$n-$date" ProtocolVersion
  prop "protocol/$n-$date" known "$(yes_no grep -qx "$date" <<<"$known")"
done < <(text | awk -F'\t' '{ print $1 ":" $2 }' | grep -oP '^\d+:|\b\d{4}-\d{2}-\d{2}\b' | awk '/:$/ { n = $0; next } { print n $0 }')
node protocol Protocol
prop protocol statesLatest "$(yes_no grep -qF "$latest" "$readme")"
for v in $v2; do prop protocol "statesV2/$v" "$(yes_no grep -qF "$v" "$readme")"; done

# Commands: `cargo run [-p P] --example X [--features F]`, `-p P`, `cargo install P`.
closure='def expand($f): ($f + [$f[] as $x | (.features[$x] // [])[] | select(test("^[A-Za-z0-9_-]+$"))] | unique) as $n
         | if $n == $f then $f else expand($n) end;'
while IFS=$'\t' read -r n cmd; do
  p=$(grep -oP '(?:-p|--package)\s+\K[\w-]+' <<<"$cmd" || echo pmcp)
  feats=$(grep -oP -- '--features[ =]\K[\w,-]+' <<<"$cmd" | tr ',' '\n' || true)
  for f in $feats; do
    node "feature/$p/$f" FeatureRef; prop "feature/$p/$f" exists "$(yes_no pkg "$p" ".features | has(\"$f\")")"
  done
  ex=$(grep -oP -- '--example\s+\K\w+' <<<"$cmd" || true)
  [ -n "$ex" ] || continue
  defaults=$(grep -q -- '--no-default-features' <<<"$cmd" && echo '[]' || echo '["default"]')
  have=$(jq -c -n --argjson d "$defaults" '$d + $ARGS.positional' --args $feats)
  node "example/$n" ExampleRun
  prop "example/$n" example "$p/$ex"
  prop "example/$n" exists "$(yes_no pkg "$p" ".targets | any(.kind == [\"example\"] and .name == \"$ex\")")"
  prop "example/$n" featuresMet "$(yes_no pkg "$p" "$closure (.targets[] | select(.kind == [\"example\"] and .name == \"$ex\") | .[\"required-features\"] // []) - expand($have) == []")"
done < <(text | grep -P '\tcargo (run|build|test|check)\b')
while IFS=: read -r n p; do
  node "package/$p" PackageRef; prop "package/$p" exists "$(yes_no pkg "$p" .name)"
done < <(text | awk -F'\t' '{ print $1 ":" $2 }' | grep -oP '^\d+:|(?:\s-p|--package)\s+\K[\w-]+' | awk '/:$/ { n = $0; next } { print n $0 }')
while read -r p; do
  [ -n "$p" ] || continue
  node "install/$p" InstallRef
  prop "install/$p" installable "$(yes_no pkg "$p" '(.publish == null) and (.targets | any(.kind == ["bin"]))')"
done < <(text | grep -oP '\tcargo install \K[\w-]+' | sort -u)
# Example names in prose and tables, and the pmcp features the README asks for.
while read -r ex; do
  [ -n "$ex" ] || continue
  node "example/$ex" ExampleRef; prop "example/$ex" exists "$(yes_no pkg pmcp ".targets | any(.kind == [\"example\"] and .name == \"$ex\")")"
done < <(prose | grep -oP '`\K[a-z][0-9]{2}_\w+(?=`)' | sort -u)
for f in $(features_of "$readme" | tr ',' ' ') $(awk -F'\t' '$3 ~ /^## Transports$/ { t = 1; next } $3 ~ /^## / { t = 0 } t && $3 ~ /^\|/' <<<"$listing" \
            | awk -F'|' '{ print $3 }' | grep -oP '`\K[\w-]+(?=`)'); do
  node "feature/pmcp/$f" FeatureRef; prop "feature/pmcp/$f" exists "$(yes_no pkg pmcp ".features | has(\"$f\")")"
done

# Links. Files of this repository must exist; book and course pages must have
# a source chapter; anything else is external. A relative link breaks on crates.io.
repo=https://github.com/paiml/rust-mcp-sdk
anchors=$(prose | sed -nE 's/^[0-9]+\t#{1,6} (.*)$/\1/p' | while read -r h; do slug "$h"; done)
i=0
while IFS=$'\t' read -r n url; do
  i=$((i + 1)); id="link/$n-$i"
  case "$url" in
    "$repo"/blob/main/*|"$repo"/tree/main/*) r=$(yes_no test -e "$root/$(sed -E 's#^[^/]+//[^/]+/[^/]+/[^/]+/(blob|tree)/main/##' <<<"$url")") ;;
    "$repo"/actions/workflows/*) r=$(yes_no test -f "$root/.github/workflows/$(sed -E 's#.*/workflows/([^/]+).*#\1#' <<<"$url")") ;;
    https://paiml.github.io/rust-mcp-sdk/book/|https://paiml.github.io/rust-mcp-sdk/course/)
      r=$(yes_no test -f "$root/pmcp-$(sed -E 's#.*/(book|course)/$#\1#' <<<"$url")/src/SUMMARY.md") ;;
    https://paiml.github.io/rust-mcp-sdk/*.html)
      r=$(yes_no test -f "$root/$(sed -E 's#.*/rust-mcp-sdk/(book|course)/(.*)\.html$#pmcp-\1/src/\2.md#' <<<"$url")") ;;
    "#"*) r=$(yes_no grep -qx "${url#\#}" <<<"$anchors") ;;
    http://*|https://*) r=external ;;
    *) r=relative ;;
  esac
  node "$id" Link; prop "$id" target "$url"; prop "$id" resolves "$r"
done < <(prose | awk -F'\t' '{ print $1 "\t" $2 }' | grep -oP '^\d+\t|\]\(\K[^)\s]+' | awk '/\t$/ { n = $0; next } { print n $0 }')

# Workspace crates: every crate that is published is listed, and every crate
# listed exists.
listed=$(awk -F'\t' '$3 ~ /^## Workspace crates$/ { t = 1; next } $3 ~ /^## / { t = 0 } t && $3 ~ /^\| `/' <<<"$listing" \
  | cut -f3- | grep -oP '^\| `\K[\w-]+')
for p in $(jq -r '.[] | select(.publish == null) | .name' <<<"$meta"); do
  node "crate/$p" Crate; prop "crate/$p" listed "$(yes_no grep -qx "$p" <<<"$listed")"
done
for p in $listed; do node "package/$p" PackageRef; prop "package/$p" exists "$(yes_no pkg "$p" .name)"; done

# Rust blocks: each must have compiled. Doctests are paired with blocks in order.
results=$(grep -oP 'ReadmeDoctests \(line \K\d+\).* \.\.\. \w+' "$doctests" | sed -E 's/\).* \.\.\. /\t/' | sort -n | cut -f2 || true)
blocks=$(awk -F'\t' '$2 ~ /^>(rust|untagged)/ { print $1 }' <<<"$listing")
k=0
for n in $blocks; do
  k=$((k + 1)); node "rust/$n" RustBlock
  prop "rust/$n" fence "$(awk -F'\t' -v n="$n" '$1 == n { print substr($2, 2) }' <<<"$listing")"
  r=$(sed -n "${k}p" <<<"$results"); [ -z "$r" ] || prop "rust/$n" compiled "$r"
done
