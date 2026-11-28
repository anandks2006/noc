# NOC (NOCTURNE) — Product Requirements

*A fast, minimal, JS-capable terminal-first browser platform, built in Rust.*

---

## 1. Why NOC exists

Five independently validated gaps, each sourced from real forum/community evidence, not assumption:

1. **The terminal-browser JS gap.** Every existing terminal browser is either no-JS-at-all (Lynx, w3m, ELinks) or full-JS-but-heavy (Browsh wraps headless Firefox; Carbonyl forks Chromium and runs at \~5 FPS / \~400% CPU, and cannot run JavaScript or WebAssembly in its lighter mode). Nobody occupies "fast, light, real JS."
2. **RAM/bloat fatigue, industry-wide.** Chrome's Gemini tab has been reported using 5GB+ RAM. Firefox users report 2-4GB idle with a single tab open. This is the oldest, most persistent browser complaint there is.
3. **Forced-AI backlash, across every major vendor.** Edge's Copilot is unremovable and widely called "heavy and annoying." Mozilla itself criticized Microsoft's AI integration as "going too far without user consent" — then shipped its own "Block AI Enhancements" switch in Firefox. Zed (a Rust-native code editor, not a browser, but the same pattern) titled a post "We're Not Building AI Features for the Money." Four independent confirmations across different product categories: people want zero AI by default, not a toggle to turn it off.
4. **Manifest V3 killed real ad-blocking in Chrome.** uBlock Origin's own developer: "There is no Manifest v3 version of uBO." Helium, a 2-person team, built a Chromium fork with uBlock Origin shipped as a built-in browser component (not an extension) and grew to \~23,000 GitHub stars in about 18 months — direct proof this specific fix has real demand.
5. **Platform risk from closed products.** Arc shut down (final date Dec 22, 2026) because its maker pivoted to an AI-first browser. Users had 30 days to export data before deletion. "Arc was a closed product: when the company behind it stops believing in it, its users have no option but to leave." An open-source, offline-capable, no-account-required browser is structurally immune to this failure mode.

**What NOC is not:** an attempt to evade any specific institution's network policy. That was considered and explicitly dropped as a design goal.

**What NOC is not (aspirationally):** a from-scratch JavaScript engine. Boa took 6 years and 100+ contributors (including a Google engineer) to reach \~94% test262 conformance and is still slower than QuickJS-NG. That path was considered and rejected for a solo/small-team project.

---

## 2. Non-negotiables

These are fixed. Changing any of them requires a new ADR, not a casual decision mid-build.

**Language & dependencies**

- Fully Rust, with exactly one sanctioned exception: the JS engine. QuickJS-NG (via `rquickjs` or similar binding) is the chosen dependency — \~10ms startup vs Boa's 1-2s, \~10MB vs Boa's 150-300MB, and Boa is documented to overflow the native stack on large React/SPA bundles that QuickJS-NG handles fine.
- `rustls`, never OpenSSL — keeps the build portable, avoids a C toolchain dependency on Windows. Must still honor the OS certificate store (relevant on networks with TLS-intercepting proxies).
- Any other external engine component (e.g., Servo pieces for visual mode, later) is a sanctioned, unpatched dependency — never vendored-and-forked in-house. This is the Manuk/OxiBrowser boundary: own the integration, not every component.

**Security & privacy**

- No telemetry, no phone-home, by default. Any analytics must be strictly opt-in and disclosed.
- Zero web requests on first launch (Helium's bar).
- Native, engine-level ad/tracker blocking, not gated behind an extension permissions API a vendor can nerf (the Manifest V3 answer).
- Zero AI features by default. If ever added: fully opt-in, no background model, no silent resource cost to users who don't enable it.
- No silent monetization of any kind. If NOC ever needs revenue, it must be structurally incapable of touching user data or rewriting user-typed URLs/traffic — i.e., architecturally prevented, not merely promised. (This is the direct lesson from Brave's affiliate-link scandal: "trust is built in drops and lost in buckets.")

**Distribution & runtime**

- Single static binary, no installer, no admin rights required — must run from a USB stick or user folder (college-lab-machine constraint).
- Sub-second cold launch.
- Low idle memory is an architectural property, not a feature list constraint: inactive tabs fully serialize and evict their JS/DOM state rather than staying warm in the background. Feature *code* (keybinding engine, gesture parser, config system) costs near-zero at idle since it's static until invoked — the real cost driver is live per-tab runtime state, which this rule controls directly.
- Cross-platform CI (Windows + Linux) from the first commit, not bolted on later.

**Process**

- No feature ships without a test that can fail. Carries over from the "no claims without tests" principle in the original PRD.
- Architecture should make adding a newly-discovered pain point cheap later — this is an explicit design goal, not an afterthought, because the pain-point list below is expected to grow.

---

## 3. Scope sequencing

1. **Text mode — the baseline product.** A terminal browser that runs real JavaScript (ChatGPT/Claude-grade SPAs) without the Carbonyl/Browsh tradeoff. Visually extremely plain by design ("looks like a failed PowerShell command") — no images, for safe/fast/low-distraction browsing. Renders from the DOM/semantic tree, not from pixel layout geometry (a layout engine's box geometry does not translate to usable terminal output — this is also where accessibility and terminal-rendering goals overlap).
2. **Visual mode — a toggle**, e.g. `noc visual <url>`, launched from the terminal. Shares the same core, same session/cookies/state as text mode. This is where a heavier dependency (Servo) becomes justifiable, since it's opt-in per-session rather than baseline.
3. **Reader / e-ink mode — deliberately last.** Clean article view plus e-reader/e-ink device support. Only begun once text and visual modes are solid.

Mode switching is not "switch in place" — one headless core process, with Text/Visual/Reader attaching as thin clients. State sharing comes from the process model, not from a mode-transition hack.

---

## 4. Pain-point → feature matrix

| Source | Validated pain point | NOC feature response |
| --- | --- | --- |
| Carbonyl / Browsh (terminal browsers) | No terminal browser is both fast and JS-capable | QuickJS-NG core, semantic-tree-driven text rendering |
| Chrome | Manifest V3 ends real ad/tracker blocking | Native, engine-level blocking, not extension-API-gated |
| Chrome (Gemini) | 5GB+ RAM in a single AI-feature tab | Zero AI by default; no background model ever running uninvited |
| Edge | Unremovable, forced Copilot; users build group policies just to escape it | Zero AI by default, structurally — not a setting to disable |
| Firefox | 2-4GB idle RAM with one tab; "stop bolting on features, fix the engine" | Idle tabs serialize/evict state; feature code is cheap, runtime state is the cost center |
| Safari | Extension ecosystem gated behind $99/yr dev account + native-app wrapping requirement | No extension-gatekeeping at all — same approach as qutebrowser |
| Brave | Privacy claim undermined by undisclosed affiliate-link insertion | Monetization, if any, structurally barred from touching user data/traffic — architectural rule, not a promise |
| Vivaldi | Years-long requests for full action-to-input binding (every action bindable to any gesture/key) | One unified action-binding system: keyboard, mouse gesture, or command — nothing hardcoded to one input method |
| qutebrowser | Proven niche for config-as-code + full keyboard control, including internal pages/PDFs, with a pass-through mode for pages that need their own input handling | Config-as-code (not GUI-settings-first); full keyboard control everywhere; pass-through mode |
| LibreWolf / Zen / Mullvad / Waterfox | "Ships everything I used to configure manually" — privacy-hardening as defaults, not toggles | Same philosophy: secure/private/lean by default, not opt-in |
| Arc (shutdown) | Closed product + cloud account dependency = users lose everything when the company pivots | Open source, offline-capable, no account required for core function |
| Helium | Small team + sourced pain points + native ad-block + zero first-launch requests = \~23k GitHub stars in 18 months | Direct template for go-to-market, even though Helium's Chromium-based architecture itself is not a model NOC follows |

---

## 5. Honest risks and open caveats

- **Dependency ceiling risk.** NOC's security/compatibility ceiling is bounded by crates it doesn't control (QuickJS-NG now, possibly Servo components later). This is a smaller risk than depending on all of Chromium or Firefox, but it is not zero — a privacy-fork community member's critique of LibreWolf/Mullvad applies here too: a wrapper's safety is bounded by its upstream, and a small team cannot single-handedly maintain an abandoned upstream.
- **"No sacrifice on JS compatibility" is the hardest acceptance test, not a given.** ChatGPT/Claude-grade SPAs lean on streaming fetch, workers, storage, crypto, and likely contenteditable-style rich text input — areas where even mature non-V8/SpiderMonkey engines are weakest. This should be tested empirically and early (load both sites headlessly, log what breaks) before committing further architecture.
- **Adoption is not something that can be engineered in advance.** The right sequence is: ship something real, let people react, then grow — not pre-securing an audience.
- **"Novelty tax" risk (from Arc).** A highly configurable, terminal-first browser has a steep learning curve by nature. That's consistent with an enthusiast/power-user audience, not a mainstream one — size expectations accordingly (Ladybird- or Zen-scale, not Chrome-scale).

---

## 6. Immediate next steps

1. Spike: load chatgpt.com and claude.ai headlessly (QuickJS-NG-based) and log exactly which web APIs/features block full functionality.
2. Write the Servo-vs-custom ADR for visual mode specifically (deferred, not blocking text-mode work).
3. Stand up Windows + Linux CI before any further feature work.
4. Draft the unified action-binding system's config format (config-as-code, qutebrowser/Vivaldi-informed) as the first cross-cutting architecture piece, since nearly every other feature will hang off it.
