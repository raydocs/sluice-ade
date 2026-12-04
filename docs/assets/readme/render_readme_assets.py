#!/usr/bin/env python3
"""Render Sluice ADE GitHub README SVGs and pure-white showcase PNGs via headless Chrome."""

import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
CHROME = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")

SLUICE_MARK_PATH = (
    '<path d="M-21.0,-38.0 L21.0,-38.0 L38.0,-21.0 L38.0,21.0 L21.0,38.0 L-21.0,38.0 L-38.0,21.0 L-38.0,-21.0 Z" '
    'fill="none" stroke="CURRENT_STROKE" stroke-width="5.2" stroke-linejoin="round"/>'
    '<path d="M-12.5,-24.0 L12.5,-24.0 L24.0,-12.5 L24.0,12.5 L12.5,24.0 L-12.5,24.0 L-24.0,12.5 L-24.0,-12.5 Z" '
    'fill="none" stroke="ACCENT_STROKE" stroke-width="3.4" stroke-linejoin="round"/>'
    '<path d="M-19.0,-4.5 L19.0,-4.5 L19.0,4.5 L-19.0,4.5 Z" fill="none" stroke="CURRENT_STROKE" stroke-width="3.0" stroke-linejoin="round"/>'
    '<path d="M-4.5,-18.0 L4.5,-18.0 L4.5,18.0 L-4.5,18.0 Z" fill="none" stroke="CURRENT_STROKE" stroke-width="3.0" stroke-linejoin="round"/>'
)

LAPTOP_SVG = (
    '<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#334155" '
    'stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" style="display:block;flex-shrink:0">'
    '<rect x="3" y="4" width="18" height="12" rx="2"/>'
    '<path d="M2 20h20"/>'
    '</svg>'
)

BRANCH_SVG = (
    '<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="#334155" '
    'stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" style="display:block;flex-shrink:0">'
    '<line x1="6" y1="3" x2="6" y2="15"/>'
    '<circle cx="18" cy="6" r="3"/>'
    '<circle cx="6" cy="18" r="3"/>'
    '<path d="M18 9a9 9 0 0 1-9 9"/>'
    '</svg>'
)


def make_logo_svg(fg: str, accent: str, badge_bg: str, badge_fg: str) -> str:
    mark = (
        SLUICE_MARK_PATH.replace("CURRENT_STROKE", fg).replace("ACCENT_STROKE", accent)
    )
    glyphs = [
        "M24,18 L6,18 C2,18 0,20 0,24 C0,28 2,30 7,31 L20,33 C25,34 27,36 27,40 C27,45 23,48 17,48 L0,48",
        "M42,17 L42,48 L67,48",
        "M80,17 L80,38 C80,45 85,48 93,48 C101,48 106,45 106,38 L106,17",
        "M124,17 L124,48",
        "M169,20 C165,17 161,16 155,16 C145,16 138,23 138,32.5 C138,42 145,49 155,49 C161,49 165,48 169,45",
        "M183,48 L183,17 L209,17 M183,32.5 L204,32.5 M183,48 L209,48",
    ]
    wordmark_paths = "".join(
        f'<path d="{d}" fill="none" stroke="{fg}" stroke-width="4.5" stroke-linecap="round" stroke-linejoin="round"/>'
        for d in glyphs
    )
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 96" width="420" height="96">\n'
        f'  <g transform="translate(48 48) scale(0.86)">{mark}</g>\n'
        f'  <g transform="translate(106 16)">{wordmark_paths}</g>\n'
        f'  <rect x="334" y="29" width="64" height="34" rx="8" fill="{badge_bg}"/>\n'
        f'  <text x="366" y="51.5" text-anchor="middle" font-family="-apple-system,BlinkMacSystemFont,Segoe UI,sans-serif" '
        f'font-size="16" font-weight="700" letter-spacing="1.6" fill="{badge_fg}">ADE</text>\n'
        '</svg>\n'
    )


def inline_mark(size: int, stroke: str, accent: str) -> str:
    mark = (
        SLUICE_MARK_PATH.replace("CURRENT_STROKE", stroke).replace("ACCENT_STROKE", accent)
    )
    return f'<svg width="{size}" height="{size}" viewBox="-46 -46 92 92" style="display:block;flex-shrink:0">{mark}</svg>'


COMMON_CSS = """
* { box-sizing: border-box; margin: 0; padding: 0; }
html, body {
  width: 100%;
  height: 100%;
  overflow: hidden;
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif;
  -webkit-font-smoothing: antialiased;
}
code, pre, .mono {
  font-family: "SF Mono", ui-monospace, Menlo, Monaco, Consolas, monospace;
}
"""


def wrap_page(width: int, height: int, dark: bool, inner_html: str, extra_css: str = "") -> str:
    if dark:
        bg_gradient = (
            "radial-gradient(1100px 760px at 14% 12%, rgba(56, 189, 248, 0.24), transparent 60%),"
            "radial-gradient(960px 720px at 88% 84%, rgba(45, 212, 191, 0.18), transparent 60%),"
            "linear-gradient(135deg, #0b1120 0%, #111827 48%, #0d1b2a 100%)"
        )
    else:
        bg_gradient = "#ffffff"
    return f"""<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
{COMMON_CSS}
.stage {{
  width: {width}px;
  height: {height}px;
  background: {bg_gradient};
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 28px;
}}
{extra_css}
</style>
</head>
<body>
<div class="stage">{inner_html}</div>
</body>
</html>
"""


def build_hero(dark: bool) -> str:
    if dark:
        win_bg = "#131720"
        side_bg = "#10141c"
        card_bg = "#181d29"
        card2_bg = "#1d2433"
        border = "rgba(255,255,255,0.09)"
        text = "#e5edf6"
        muted = "#8b9bb4"
        dim = "#60708a"
        accent = "#38bdf8"
        accent_soft = "rgba(56, 189, 248, 0.14)"
        green = "#34d399"
        green_bg = "rgba(16, 185, 129, 0.12)"
        red = "#f87171"
        red_bg = "rgba(239, 68, 68, 0.12)"
        bubble_bg = "#1f293b"
        diff_hdr = "#161c28"
        btn_bg = "#e5edf6"
        btn_fg = "#0f172a"
        shadow = "0 32px 90px rgba(0, 0, 0, 0.48)"
    else:
        win_bg = "#ffffff"
        side_bg = "#fafafb"
        card_bg = "#f8fafc"
        card2_bg = "#e2e8f0"
        border = "#e2e8f0"
        text = "#0f172a"
        muted = "#475569"
        dim = "#64748b"
        accent = "#0284c7"
        accent_soft = "#e0f2fe"
        green = "#047857"
        green_bg = "#ecfdf5"
        red = "#b91c1c"
        red_bg = "#fef2f2"
        bubble_bg = "#f8fafc"
        diff_hdr = "#f8fafc"
        btn_bg = "#0f172a"
        btn_fg = "#ffffff"
        shadow = "0 18px 48px rgba(15, 23, 42, 0.08), 0 2px 8px rgba(15, 23, 42, 0.04)"

    mark_svg = inline_mark(22, text, accent)
    extra_css = f"""
    .win {{
      width: 1536px;
      height: 984px;
      background: {win_bg};
      border: 1px solid {border};
      border-radius: 16px;
      box-shadow: {shadow};
      display: grid;
      grid-template-columns: 286px 1fr 488px;
      overflow: hidden;
      color: {text};
    }}
    .sidebar {{
      background: {side_bg};
      border-right: 1px solid {border};
      display: flex;
      flex-direction: column;
      padding: 18px 16px;
    }}
    .top-icons {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      color: {muted};
      font-size: 14px;
      font-weight: 500;
      margin-bottom: 16px;
    }}
    .org-pill {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      background: {card_bg};
      border: 1px solid {border};
      border-radius: 10px;
      padding: 10px 12px;
      margin-bottom: 16px;
      font-size: 15px;
      font-weight: 600;
    }}
    .nav-item {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      padding: 8px 10px;
      border-radius: 8px;
      font-size: 14px;
      color: {text};
      margin-bottom: 2px;
    }}
    .kbd {{
      font-size: 11px;
      color: {muted};
      background: {card_bg};
      border: 1px solid {border};
      padding: 2px 6px;
      border-radius: 5px;
    }}
    .section-hdr {{
      display: flex;
      justify-content: space-between;
      font-size: 12px;
      font-weight: 600;
      color: {muted};
      margin: 18px 10px 8px;
      text-transform: uppercase;
      letter-spacing: 0.04em;
    }}
    .sess-row {{
      display: flex;
      justify-content: space-between;
      align-items: center;
      padding: 7px 10px;
      border-radius: 8px;
      font-size: 13.5px;
      color: {text};
    }}
    .sess-row.active {{
      background: {accent_soft};
      color: {accent};
      font-weight: 600;
    }}
    .sess-time {{
      font-size: 12px;
      color: {dim};
      margin-left: 8px;
      white-space: nowrap;
    }}
    .proj-hdr {{
      display: flex;
      justify-content: space-between;
      padding: 7px 10px;
      font-size: 13.5px;
      font-weight: 600;
      color: {text};
      margin-top: 6px;
    }}
    .meter-card {{
      margin-top: auto;
      background: {win_bg if not dark else card_bg};
      border: 1px solid {border};
      border-radius: 12px;
      padding: 12px 14px;
    }}
    .bar-track {{
      height: 6px;
      border-radius: 99px;
      background: {card2_bg};
      margin: 8px 0 6px;
      overflow: hidden;
    }}
    .bar-fill {{
      height: 100%;
      width: 24%;
      background: linear-gradient(90deg, {accent}, #14b8a6);
      border-radius: 99px;
    }}
    .user-row {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      padding: 12px 4px 2px;
      font-size: 14px;
      font-weight: 500;
    }}
    .avatar {{
      width: 28px;
      height: 28px;
      border-radius: 99px;
      background: {accent_soft};
      color: {accent};
      display: inline-flex;
      align-items: center;
      justify-content: center;
      font-size: 12px;
      font-weight: 700;
      margin-right: 10px;
    }}
    .center {{
      display: flex;
      flex-direction: column;
      background: {win_bg};
      border-right: 1px solid {border};
    }}
    .top-bar {{
      height: 54px;
      border-bottom: 1px solid {border};
      display: flex;
      align-items: center;
      justify-content: space-between;
      padding: 0 24px;
      font-size: 14.5px;
      font-weight: 600;
    }}
    .top-meta {{
      display: flex;
      align-items: center;
      gap: 14px;
      font-size: 13px;
      font-weight: 500;
      color: {muted};
    }}
    .pill {{
      background: {accent_soft};
      color: {accent};
      border-radius: 99px;
      padding: 3px 10px;
      font-size: 12px;
      font-weight: 600;
    }}
    .thread {{
      flex: 1;
      padding: 28px 34px;
      display: flex;
      flex-direction: column;
      gap: 18px;
    }}
    .user-bubble {{
      align-self: flex-end;
      max-width: 78%;
      background: {bubble_bg};
      border: 1px solid {border};
      padding: 14px 18px;
      border-radius: 14px;
      font-size: 15px;
      line-height: 1.5;
    }}
    .agent-p {{
      font-size: 15.5px;
      line-height: 1.62;
      color: {text};
    }}
    .step-box {{
      background: {card_bg};
      border: 1px solid {border};
      border-radius: 12px;
      padding: 12px 16px;
      display: flex;
      flex-direction: column;
      gap: 8px;
      font-size: 13.5px;
      color: {muted};
    }}
    .step-line {{
      display: flex;
      justify-content: space-between;
      align-items: center;
    }}
    .composer {{
      margin: 0 28px 24px;
      background: {card_bg};
      border: 1px solid {border};
      border-radius: 16px;
      padding: 16px 18px;
    }}
    .composer-input {{
      font-size: 15px;
      color: {dim};
      margin-bottom: 18px;
    }}
    .composer-bar {{
      display: flex;
      align-items: center;
      justify-content: space-between;
      font-size: 13.5px;
      color: {muted};
    }}
    .wb {{
      display: flex;
      flex-direction: column;
      background: {side_bg};
    }}
    .wb-tabs {{
      height: 54px;
      border-bottom: 1px solid {border};
      display: flex;
      align-items: center;
      gap: 10px;
      padding: 0 18px;
      font-size: 13.5px;
      font-weight: 600;
    }}
    .wb-tab-active {{
      background: {win_bg if not dark else card_bg};
      border: 1px solid {border};
      padding: 6px 12px;
      border-radius: 8px;
      color: {text};
    }}
    .wb-tab {{
      color: {muted};
      padding: 6px 10px;
    }}
    .diff-file {{
      border-bottom: 1px solid {border};
      background: {win_bg};
    }}
    .diff-hdr {{
      background: {diff_hdr};
      padding: 9px 16px;
      font-size: 13px;
      font-weight: 600;
      display: flex;
      justify-content: space-between;
      border-bottom: 1px solid {border};
    }}
    .diff-hunk {{
      padding: 5px 16px;
      font-size: 12px;
      color: {dim};
      border-bottom: 1px solid {border};
      background: {win_bg};
    }}
    .diff-code {{
      padding: 8px 0;
      font-size: 12.2px;
      line-height: 1.58;
      background: {win_bg};
    }}
    .d-line {{
      display: flex;
      padding: 1px 14px;
      white-space: pre;
    }}
    .d-add {{ background: {green_bg}; color: {green}; }}
    .d-del {{ background: {red_bg}; color: {red}; }}
    .d-ln {{ width: 32px; color: {dim}; user-select: none; }}
    .wb-footer {{
      margin-top: auto;
      padding: 14px 16px;
      border-top: 1px solid {border};
      background: {win_bg};
    }}
    .commit-row {{
      display: flex;
      gap: 8px;
      margin-top: 8px;
    }}
    .commit-box {{
      flex: 1;
      background: {card_bg};
      border: 1px solid {border};
      border-radius: 8px;
      padding: 8px 12px;
      font-size: 13px;
      color: {muted};
    }}
    .commit-btn {{
      background: {btn_bg};
      color: {btn_fg};
      border-radius: 8px;
      padding: 8px 16px;
      font-size: 13px;
      font-weight: 600;
    }}
    """

    inner = f"""
    <div class="win">
      <div class="sidebar">
        <div class="top-icons">
          <span>Sluice ADE</span>
          <span>⌘K · ⇄</span>
        </div>
        <div class="org-pill">
          <div style="display:flex;align-items:center;gap:10px;">
            {mark_svg}
            <span>Sluice Workspace</span>
          </div>
          <span style="color:{muted};font-size:12px;">⌄</span>
        </div>
        <div class="nav-item"><span>+ New session</span><span class="kbd">⌘N</span></div>
        <div class="nav-item"><span>Inbox</span><span class="kbd">2</span></div>
        <div class="nav-item"><span>Artifacts</span></div>

        <div class="section-hdr"><span>Sessions</span><span>v</span></div>
        <div class="sess-row"><span>Audit privacy masking regex</span><span class="sess-time">14m</span></div>
        <div class="sess-row"><span>Configure node failover</span><span class="sess-time">2h</span></div>
        <div class="sess-row"><span>Add CLI device status flags</span><span class="sess-time">1d</span></div>

        <div class="section-hdr"><span>Projects</span><span>+</span></div>
        <div class="proj-hdr"><span>sluice-ade</span><span style="color:{dim};">3</span></div>
        <div class="sess-row active"><span>Harden node quota enforcement</span><span class="sess-time">now</span></div>
        <div class="sess-row"><span>Rebrand bundle to Sluice.app</span><span class="sess-time">1h</span></div>
        <div class="sess-row"><span>Verify keyring migration</span><span class="sess-time">3h</span></div>

        <div class="proj-hdr"><span>sluice-gateway</span><span style="color:{dim};">2</span></div>
        <div class="sess-row"><span>Reconcile upstream 5h header</span><span class="sess-time">2d</span></div>
        <div class="sess-row"><span>Add loopback bind guard</span><span class="sess-time">4d</span></div>

        <div class="meter-card">
          <div style="display:flex;justify-content:space-between;font-size:12.5px;font-weight:600;">
            <span>Sluice Usage Limit</span>
            <span style="color:{accent};">24%</span>
          </div>
          <div class="bar-track"><div class="bar-fill"></div></div>
          <div style="font-size:12px;color:{muted};">5h window 24% · 7d 41% · Node OK</div>
        </div>
        <div class="user-row">
          <div style="display:flex;align-items:center;">
            <span class="avatar">SU</span><span>Sluice User</span>
          </div>
          <span style="color:{muted};">⚙</span>
        </div>
      </div>

      <div class="center">
        <div class="top-bar">
          <div>Harden node quota enforcement <span style="color:{muted};font-weight:400;">v</span></div>
          <div class="top-meta">
            <span class="pill">Sluice Node · Privacy Mask ON</span>
            <span>$0.14</span>
            <span class="mono">feat/node-quota</span>
          </div>
        </div>

        <div class="thread">
          <div class="user-bubble">
            Wire live <code class="mono">/v1/sluice/usage</code> quota headers into <code class="mono">sluice-bridge</code> and enforce reset boundaries before launching new agent turns.
          </div>

          <div class="agent-p">
            I inspected the node quota parser and local desktop meter. Everything now reads unified 5-hour and 7-day usage windows from the Sluice node gateway and refreshes automatically before each session dispatch.
          </div>

          <div class="step-box">
            <div class="step-line"><span>Edited <code class="mono">crates/sluice-bridge/src/quota.rs</code></span><span style="color:{green};">+11 -2</span></div>
            <div class="step-line"><span>Edited <code class="mono">apps/desktop/src/workspace/usage_meter.rs</code></span><span style="color:{green};">+8 -1</span></div>
            <div class="step-line"><span>Ran <code class="mono">cargo test -p sluice-bridge --locked</code></span><span style="color:{accent};">7 passed</span></div>
          </div>

          <div class="agent-p">
            Verified: expired windows reset cleanly, privacy masking leaves model identifiers intact, and <code class="mono">~/.sluice</code> persists state with <code class="mono">0700 / 0600</code> permissions.
          </div>
        </div>

        <div class="composer">
          <div class="composer-input">Reply to Claude Opus in Sluice...</div>
          <div class="composer-bar">
            <div style="display:flex;align-items:center;gap:12px;">
              <span style="font-weight:600;color:{text};">+ · Claude Opus · Default</span>
              <span class="pill">Sluice Node</span>
            </div>
            <div style="display:flex;align-items:center;gap:10px;">
              <span>Masking: Active</span>
              <span style="background:{btn_bg};color:{btn_fg};width:28px;height:28px;border-radius:99px;display:inline-flex;align-items:center;justify-content:center;font-weight:700;">↑</span>
            </div>
          </div>
        </div>
      </div>

      <div class="wb">
        <div class="wb-tabs">
          <span class="wb-tab-active">Changes</span>
          <span class="wb-tab">Files</span>
          <span class="wb-tab">Terminal</span>
          <span class="wb-tab">Browser</span>
        </div>

        <div class="diff-file">
          <div class="diff-hdr">
            <span class="mono">crates/sluice-bridge/src/quota.rs</span>
            <span style="color:{green};">+11 -2</span>
          </div>
          <div class="diff-hunk mono">@@ -42,6 +42,11 @@ pub fn merge_window_headers</div>
          <div class="diff-code mono">
            <div class="d-line"><span class="d-ln">42</span><span>  let reset_at = parse_reset(headers)?;</span></div>
            <div class="d-line d-del"><span class="d-ln">43</span><span>- let pct = raw_pct.min(100.0);</span></div>
            <div class="d-line d-add"><span class="d-ln">43</span><span>+ let pct = if reset_passed(reset_at) {{ 0.0 }}</span></div>
            <div class="d-line d-add"><span class="d-ln">44</span><span>+     else {{ raw_pct.clamp(0.0, 100.0) }};</span></div>
            <div class="d-line"><span class="d-ln">45</span><span>  snapshot.update_window(kind, pct, reset_at);</span></div>
          </div>
        </div>

        <div class="diff-file">
          <div class="diff-hdr">
            <span class="mono">apps/desktop/src/workspace/usage_meter.rs</span>
            <span style="color:{green};">+8 -1</span>
          </div>
          <div class="diff-hunk mono">@@ -88,5 +88,8 @@ impl UsageMeterState</div>
          <div class="diff-code mono">
            <div class="d-line"><span class="d-ln">88</span><span>  pub fn badge_label(&amp;self) -&gt; String {{</span></div>
            <div class="d-line d-del"><span class="d-ln">89</span><span>-     format!("Quota {{:.0}}%", self.five_hour)</span></div>
            <div class="d-line d-add"><span class="d-ln">89</span><span>+     format!("5h {{:.0}}% · 7d {{:.0}}%",</span></div>
            <div class="d-line d-add"><span class="d-ln">90</span><span>+         self.five_hour, self.seven_day)</span></div>
            <div class="d-line"><span class="d-ln">91</span><span>  }}</span></div>
          </div>
        </div>

        <div class="wb-footer">
          <div style="font-size:12.5px;color:{muted};">2 files ready · <span style="color:{green};">+19</span> <span style="color:{red};">-3</span></div>
          <div class="commit-row">
            <div class="commit-box">Sync Sluice node quota boundaries</div>
            <div class="commit-btn">Commit</div>
          </div>
        </div>
      </div>
    </div>
    """
    return wrap_page(1660, 1100, dark, inner, extra_css)


def build_agents_card() -> str:
    extra_css = """
    .card {
      width: 716px;
      height: 584px;
      background: #ffffff;
      border: 1px solid #e2e8f0;
      border-radius: 16px;
      box-shadow: 0 16px 40px rgba(15, 23, 42, 0.08), 0 2px 8px rgba(15, 23, 42, 0.04);
      display: flex;
      flex-direction: column;
      overflow: hidden;
      color: #0f172a;
    }
    .hdr {
      height: 54px;
      background: #fafafb;
      border-bottom: 1px solid #e2e8f0;
      padding: 0 18px;
      display: flex;
      align-items: center;
      justify-content: space-between;
      font-size: 14px;
    }
    .hdr-pill {
      background: #ffffff;
      border: 1px solid #e2e8f0;
      padding: 6px 14px;
      border-radius: 9px;
      font-weight: 600;
      color: #0f172a;
    }
    .cols {
      flex: 1;
      display: grid;
      grid-template-columns: 260px 1fr;
    }
    .left {
      background: #fafafb;
      border-right: 1px solid #e2e8f0;
      padding: 16px;
      display: flex;
      flex-direction: column;
      gap: 5px;
    }
    .search {
      background: #ffffff;
      border: 1px solid #e2e8f0;
      border-radius: 9px;
      padding: 9px 12px;
      color: #64748b;
      font-size: 13.5px;
      margin-bottom: 8px;
    }
    .grp { font-size: 11.5px; color: #64748b; margin: 9px 6px 3px; text-transform: uppercase; letter-spacing: 0.05em; font-weight: 600; }
    .opt {
      padding: 8px 12px;
      border-radius: 9px;
      font-size: 14px;
      display: flex;
      justify-content: space-between;
      align-items: center;
      color: #0f172a;
    }
    .opt.sel {
      background: #e0f2fe;
      color: #0369a1;
      font-weight: 600;
    }
    .right {
      background: #ffffff;
      padding: 20px 24px;
      display: flex;
      flex-direction: column;
      gap: 18px;
    }
    .seg {
      display: grid;
      grid-template-columns: repeat(3, 1fr);
      background: #f1f5f9;
      border: 1px solid #e2e8f0;
      border-radius: 10px;
      padding: 4px;
      gap: 4px;
      font-size: 13px;
      text-align: center;
    }
    .seg div { padding: 8px 6px; border-radius: 7px; color: #475569; }
    .seg .on { background: #ffffff; color: #0f172a; font-weight: 600; box-shadow: 0 1px 3px rgba(15, 23, 42, 0.08); }
    .pills {
      display: flex;
      gap: 6px;
      background: #f1f5f9;
      border: 1px solid #e2e8f0;
      border-radius: 10px;
      padding: 4px;
      font-size: 13px;
    }
    .pills span { flex: 1; text-align: center; padding: 7px 4px; border-radius: 7px; color: #475569; }
    .pills .on { background: #ffffff; color: #0f172a; font-weight: 600; box-shadow: 0 1px 3px rgba(15, 23, 42, 0.08); }
    """
    mark = inline_mark(18, "#0f172a", "#0284c7")
    inner = f"""
    <div class="card">
      <div class="hdr">
        <div style="display:flex;align-items:center;gap:8px;color:#475569;font-weight:600;">{mark} <span>Sluice Router</span></div>
        <div class="hdr-pill">Claude Opus · Sluice Node</div>
      </div>
      <div class="cols">
        <div class="left">
          <div class="search">Search agents and models...</div>
          <div class="grp">Auto</div>
          <div class="opt"><span>Auto · any agent</span></div>
          <div class="grp">Claude Code</div>
          <div class="opt sel"><span>Opus 4 · Default</span><span>✓</span></div>
          <div class="opt"><span>Sonnet 4</span></div>
          <div class="grp">Codex &amp; Others</div>
          <div class="opt"><span>Codex · GPT-5</span></div>
          <div class="opt"><span>Cursor Agent</span></div>
          <div class="opt"><span>Antigravity</span></div>
          <div style="margin-top:auto;font-size:12px;color:#64748b;padding:4px;">↑↓ move · ↵ select · esc close</div>
        </div>
        <div class="right">
          <div style="display:flex;justify-content:space-between;align-items:center;">
            <span style="font-size:17px;font-weight:700;">Claude Opus · Sluice Node</span>
            <span style="color:#0284c7;font-size:13px;font-weight:600;">★ Favorite</span>
          </div>
          <div>
            <div style="font-size:13px;color:#475569;margin-bottom:8px;font-weight:500;">Route &amp; usage source</div>
            <div class="seg">
              <div>Auto</div>
              <div>Own Plan</div>
              <div class="on">Sluice Node</div>
            </div>
            <div style="font-size:12.5px;color:#0284c7;margin-top:9px;font-weight:500;">
              Routed via Sluice Node Gateway · 5h quota 24% · Privacy Mask ON
            </div>
          </div>
          <div>
            <div style="font-size:13px;color:#475569;margin-bottom:8px;font-weight:500;">Reasoning</div>
            <div class="pills">
              <span class="on">Default</span><span>Low</span><span>Medium</span><span>High</span><span>Max</span>
            </div>
          </div>
          <div>
            <div style="font-size:13px;color:#475569;margin-bottom:8px;font-weight:500;">Permissions</div>
            <div class="pills">
              <span>Ask</span><span>Edits</span><span class="on">Auto</span><span>Locked</span>
            </div>
            <div style="font-size:12.5px;color:#475569;margin-top:8px;">
              Auto · Runs commands locally inside your Sluice worktree
            </div>
          </div>
        </div>
      </div>
    </div>
    """
    return wrap_page(800, 667, False, inner, extra_css)


def build_workbench_card() -> str:
    extra_css = """
    .card {
      width: 716px;
      height: 584px;
      background: #ffffff;
      border: 1px solid #e2e8f0;
      border-radius: 16px;
      box-shadow: 0 16px 40px rgba(15, 23, 42, 0.08), 0 2px 8px rgba(15, 23, 42, 0.04);
      display: flex;
      flex-direction: column;
      overflow: hidden;
      color: #0f172a;
    }
    .hdr {
      background: #fafafb;
      padding: 15px 20px;
      border-bottom: 1px solid #e2e8f0;
      display: flex;
      justify-content: space-between;
      align-items: center;
      font-size: 15px;
      font-weight: 600;
    }
    .fhdr {
      background: #f8fafc;
      padding: 10px 20px;
      font-size: 13.5px;
      font-weight: 600;
      display: flex;
      justify-content: space-between;
      border-bottom: 1px solid #e2e8f0;
    }
    .hunk {
      padding: 6px 20px;
      font-size: 12.5px;
      color: #64748b;
      border-bottom: 1px solid #f1f5f9;
      background: #ffffff;
    }
    .code {
      padding: 8px 0;
      font-size: 13px;
      line-height: 1.62;
      background: #ffffff;
    }
    .ln { display: flex; padding: 1px 20px; white-space: pre; }
    .add { background: #ecfdf5; color: #047857; }
    .del { background: #fef2f2; color: #b91c1c; }
    .num { width: 34px; color: #94a3b8; }
    """
    inner = """
    <div class="card">
      <div class="hdr">
        <span>Uncommitted changes · Sluice Workbench</span>
        <span style="color:#475569;font-size:13.5px;">2 files · +19 -3</span>
      </div>
      <div class="fhdr mono"><span>crates/sluice-bridge/src/quota.rs</span><span style="color:#047857;">+11 -2</span></div>
      <div class="hunk mono">@@ -42,6 +42,11 @@ pub fn merge_window_headers</div>
      <div class="code mono">
        <div class="ln"><span class="num">42</span><span>  let reset_at = parse_reset(headers)?;</span></div>
        <div class="ln del"><span class="num">43</span><span>- let pct = raw_pct.min(100.0);</span></div>
        <div class="ln add"><span class="num">43</span><span>+ let pct = if reset_passed(reset_at) { 0.0 }</span></div>
        <div class="ln add"><span class="num">44</span><span>+     else { raw_pct.clamp(0.0, 100.0) };</span></div>
        <div class="ln"><span class="num">45</span><span>  snapshot.update_window(kind, pct, reset_at);</span></div>
      </div>
      <div class="fhdr mono"><span>apps/desktop/src/workspace/usage_meter.rs</span><span style="color:#047857;">+8 -1</span></div>
      <div class="hunk mono">@@ -88,5 +88,8 @@ impl UsageMeterState</div>
      <div class="code mono">
        <div class="ln"><span class="num">88</span><span>  pub fn badge_label(&amp;self) -&gt; String {</span></div>
        <div class="ln del"><span class="num">89</span><span>-     format!("Quota {:.0}%", self.five_hour)</span></div>
        <div class="ln add"><span class="num">89</span><span>+     format!("5h {:.0}% · 7d {:.0}%",</span></div>
        <div class="ln add"><span class="num">90</span><span>+         self.five_hour, self.seven_day)</span></div>
        <div class="ln"><span class="num">91</span><span>  }</span></div>
      </div>
      <div style="margin-top:auto;padding:13px 20px;background:#fafafb;border-top:1px solid #e2e8f0;display:flex;justify-content:space-between;align-items:center;font-size:13px;color:#475569;">
        <span>Checks · 7 bridge tests passed</span>
        <span style="background:#0f172a;color:#ffffff;padding:6px 14px;border-radius:8px;font-weight:700;">Commit</span>
      </div>
    </div>
    """
    return wrap_page(800, 667, False, inner, extra_css)


def build_sessions_card() -> str:
    extra_css = """
    .card {
      width: 460px;
      height: 584px;
      background: #ffffff;
      border: 1px solid #e2e8f0;
      border-radius: 16px;
      box-shadow: 0 16px 40px rgba(15, 23, 42, 0.08), 0 2px 8px rgba(15, 23, 42, 0.04);
      display: flex;
      flex-direction: column;
      padding: 20px 22px;
      color: #0f172a;
    }
    .proj { font-size: 14.5px; font-weight: 700; margin-top: 12px; display: flex; justify-content: space-between; color: #0f172a; }
    .row {
      display: flex;
      justify-content: space-between;
      padding: 8px 10px;
      border-radius: 8px;
      font-size: 14px;
      margin-top: 3px;
      color: #334155;
    }
    .row.on { background: #e0f2fe; color: #0369a1; font-weight: 600; }
    .tm { color: #64748b; font-size: 12.5px; }
    .meter {
      margin-top: auto;
      background: #f8fafc;
      border: 1px solid #e2e8f0;
      border-radius: 12px;
      padding: 14px 16px;
    }
    .track { height: 7px; border-radius: 99px; background: #e2e8f0; margin: 10px 0 8px; overflow: hidden; }
    .fill { height: 100%; width: 24%; background: linear-gradient(90deg, #0284c7, #14b8a6); border-radius: 99px; }
    """
    mark = inline_mark(20, "#0f172a", "#0284c7")
    inner = f"""
    <div class="card">
      <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;">
        <div style="display:flex;align-items:center;gap:10px;font-weight:700;font-size:15px;">{mark} Projects</div>
        <span style="color:#64748b;font-size:18px;">+</span>
      </div>

      <div class="proj"><span>sluice-ade</span><span class="tm">3</span></div>
      <div class="row on"><span>Harden node quota enforcement</span><span class="tm">now</span></div>
      <div class="row"><span>Rebrand bundle to Sluice.app</span><span class="tm">1h</span></div>
      <div class="row"><span>Verify keyring migration</span><span class="tm">3h</span></div>

      <div class="proj"><span>sluice-gateway</span><span class="tm">2</span></div>
      <div class="row"><span>Reconcile upstream 5h header</span><span class="tm">2d</span></div>
      <div class="row"><span>Add loopback bind guard</span><span class="tm">4d</span></div>

      <div class="proj"><span>harness-evals</span><span class="tm">1</span></div>
      <div class="row"><span>Run synthetic ADE smoke suite</span><span class="tm">5d</span></div>

      <div class="meter">
        <div style="display:flex;justify-content:space-between;font-size:13.5px;font-weight:600;">
          <span>Sluice Usage Limit</span>
          <span style="color:#0284c7;">24% used</span>
        </div>
        <div class="track"><div class="fill"></div></div>
        <div style="font-size:12.5px;color:#475569;">5h window 24% · 7d 41% · resets in 3h 18m</div>
      </div>

      <div style="display:flex;justify-content:space-between;align-items:center;padding-top:14px;font-size:14px;color:#334155;">
        <span>Sluice User · ~/.sluice</span>
        <span style="color:#64748b;">⚙</span>
      </div>
    </div>
    """
    return wrap_page(800, 667, False, inner, extra_css)


def build_anywhere_card() -> str:
    extra_css = """
    .wrap {
      width: 680px;
      height: 540px;
      background: #ffffff;
      border: 1px solid #e2e8f0;
      border-radius: 16px;
      box-shadow: 0 16px 40px rgba(15, 23, 42, 0.08), 0 2px 8px rgba(15, 23, 42, 0.04);
      padding: 22px 24px;
      color: #0f172a;
    }
    .bar {
      display: flex;
      gap: 12px;
      margin-bottom: 18px;
    }
    .btn {
      background: #f8fafc;
      border: 1px solid #e2e8f0;
      border-radius: 10px;
      padding: 10px 14px;
      font-size: 14px;
      font-weight: 600;
      display: inline-flex;
      align-items: center;
      gap: 8px;
      color: #0f172a;
    }
    .menu {
      width: 500px;
      background: #ffffff;
      border: 1px solid #e2e8f0;
      border-radius: 14px;
      padding: 14px;
      box-shadow: 0 12px 32px rgba(15, 23, 42, 0.08);
    }
    .item {
      padding: 12px 14px;
      border-radius: 10px;
      margin-top: 6px;
    }
    .item.on {
      background: #f0f9ff;
      border: 1px solid #bae6fd;
    }
    """
    inner = f"""
    <div class="wrap">
      <div class="bar">
        <div class="btn">{LAPTOP_SVG} <span>This computer ⌄</span></div>
        <div class="btn">{BRANCH_SVG} <span>New worktree from main ⌄</span></div>
      </div>
      <div class="menu">
        <div style="font-size:12px;color:#64748b;padding:4px 12px 6px;text-transform:uppercase;letter-spacing:0.05em;font-weight:600;">Execution Target</div>
        <div class="item on">
          <div style="display:flex;justify-content:space-between;font-size:15px;font-weight:700;color:#0369a1;">
            <span>This computer</span><span>✓</span>
          </div>
          <div style="font-size:13px;color:#334155;margin-top:4px;line-height:1.45;">
            Stops when this computer sleeps or Sluice quits. Uses local files and privacy masking.
          </div>
        </div>
        <div class="item">
          <div style="font-size:15px;font-weight:700;color:#0f172a;">Sluice Node</div>
          <div style="font-size:13px;color:#475569;margin-top:4px;line-height:1.45;">
            Routes through your Sluice node gateway with unified 5h/7d usage quotas.
          </div>
        </div>
        <div style="border-top:1px solid #e2e8f0;margin:12px 0 8px;"></div>
        <div style="padding:8px 14px;font-size:14px;color:#0284c7;font-weight:600;">+ Connect a Sluice node...</div>
      </div>
    </div>
    """
    return wrap_page(800, 667, False, inner, extra_css)


def render_png(html: str, width: int, height: int, out_path: Path) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        html_path = Path(tmp) / "scene.html"
        html_path.write_bytes(html.encode("utf-8"))
        cmd = [
            str(CHROME),
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            "--force-device-scale-factor=1",
            f"--window-size={width},{height}",
            f"--screenshot={out_path}",
            html_path.as_uri(),
        ]
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def main() -> None:
    if not CHROME.is_file():
        raise SystemExit(f"Google Chrome not found at {CHROME}")

    (HERE / "logo-dark.svg").write_bytes(
        make_logo_svg("#F1F5F9", "#38BDF8", "rgba(56,189,248,0.18)", "#7DD3FC").encode("utf-8")
    )
    (HERE / "logo-light.svg").write_bytes(
        make_logo_svg("#0F172A", "#0284C7", "#E0F2FE", "#0369A1").encode("utf-8")
    )

    scenes = [
        ("hero-dark.png", 1660, 1100, build_hero(True)),
        ("hero-light.png", 1660, 1100, build_hero(False)),
        ("agents.png", 800, 667, build_agents_card()),
        ("workbench.png", 800, 667, build_workbench_card()),
        ("sessions.png", 800, 667, build_sessions_card()),
        ("anywhere.png", 800, 667, build_anywhere_card()),
    ]
    for name, w, h, html in scenes:
        render_png(html, w, h, HERE / name)
        print(f"Rendered {name} ({w}x{h})")


if __name__ == "__main__":
    main()
