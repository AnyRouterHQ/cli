#!/usr/bin/env bash
# Write a shareable benchmark page (bench.html) from the current history.
#
#   ./rattle/bench-page.sh [output file]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here/bench.html}
summary=$("$here/bench-diff.sh" | sed 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g')

cat > "$out" <<HTML
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>Rattle vs Rust benchmark</title>
<meta name="description" content="Repeated benchmark rounds of the Rattle and Rust builds of the anyr ports, with machine specs.">
<style>
  :root {
    --bg: #f5f6f5; --surface: #ffffff; --ink: #171c1e; --muted: #5c686d; --line: #d9dee0;
    --accent: #0d675c; --accent-soft: #e0eeeb;
    --mono: "IBM Plex Mono", ui-monospace, Menlo, monospace;
    --sans: "IBM Plex Sans", system-ui, -apple-system, sans-serif;
    --display: "Space Grotesk", var(--sans);
    color-scheme: light;
  }
  @media (prefers-color-scheme: dark) {
    :root:not([data-theme="light"]) {
      --bg: #111516; --surface: #181f21; --ink: #e6eaea; --muted: #97a3a6; --line: #2a3234;
      --accent: #63c8b9; --accent-soft: #16302c; color-scheme: dark;
    }
  }
  :root[data-theme="dark"] {
    --bg: #111516; --surface: #181f21; --ink: #e6eaea; --muted: #97a3a6; --line: #2a3234;
    --accent: #63c8b9; --accent-soft: #16302c; color-scheme: dark;
  }
  * { box-sizing: border-box; }
  body {
    margin: 0; background: var(--bg); color: var(--ink); font-family: var(--sans);
    line-height: 1.6; padding-left: max(20px, env(safe-area-inset-left, 0px));
    padding-right: max(20px, env(safe-area-inset-right, 0px)); padding-block: 3rem 4rem;
  }
  .wrap { max-width: 860px; margin: 0 auto; }
  h1 { font-family: var(--display); font-size: clamp(2rem, 6vw, 3rem); letter-spacing: -0.02em; margin: 0 0 0.6rem; }
  p { max-width: 70ch; margin: 0 0 1rem; }
  .card { background: var(--surface); border: 1px solid var(--line); border-radius: 12px; padding: 1rem 1.1rem; overflow-x: auto; margin: 0 0 1.2rem; }
  pre { margin: 0; font-family: var(--mono); font-size: 0.76rem; line-height: 1.6; white-space: pre; }
  .muted { color: var(--muted); font-size: 0.9rem; }
</style>
</head>
<body>
<div class="wrap">
  <h1>Rattle vs Rust benchmark</h1>
  <p>Every row is one round's median over 100 runs. Rattle is built whole-program at O3, Rust at O3, O2 and O0, on the same workload, and both sides print the same checksum.</p>
  <div class="card"><pre>$summary</pre></div>
  <p class="muted">Rows with fewer than five rounds are left out. The history is in rattle/bench-history.md; regenerate this page with rattle/bench-page.sh.</p>
</div>
</body>
</html>
HTML
echo "wrote $out"
