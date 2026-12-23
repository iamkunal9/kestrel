# 0076. Glass panels: one native glass sheet per transient window, ink on top, system font, one row per tool

- **Status:** Accepted
- **Date:** 2026-12-23
- **Supersedes:** 0013 (bundled fonts)
- **Amends:** 0046 (Option B), 0073 (launcher layout), 0075 (panel layout, tool hues, Option A)

## Context
The user found the ADR-0075 redesign still too far from Apple's Liquid Glass, and asked for something that looks good, uses few resources and has the best UX. ADR-0046 and ADR-0075 had left translucency out because GPUI's own blurred window is a square view with no corner radius, and because contrast would depend on the wallpaper.

Apple's guidance: glass is a layer for controls and navigation, not content; use it sparingly; never glass on glass; keep corners concentric; test with reduced transparency. NN/g's criticism of Liquid Glass is about legibility and needless motion.

Measured on macOS 27.0.1 (Apple M2):
- An `NSGlassEffectView` placed under GPUI's Metal view shows through a transparent GPUI window, with its own rounded corners, rim and shadow.
- Extremes with no tint of ours: dark glass over pure white renders `#8B8B8B`; light glass over pure black renders `#999999`.
- Release build, panel open and idle: Kestrel 0.0% CPU, 25 MB (menu-bar panel) and 36 MB (launcher). WindowServer rose from 11.1% to about 13% in one noisy sample, only while a panel is open.
- Removing the bundled fonts: binary 8,186,768 → 7,858,400 bytes.

## Decision
- **One glass sheet per transient window** (menu-bar panel, launcher, clipboard history, capture toast): `kestrel_platform::attach_glass` adds one `NSGlassEffectView` (macOS 26+) or a masked `NSVisualEffectView` (macOS 14–15) below the content. Settings and first run stay opaque.
- **Ink tokens:** fills, hairlines and text are white or black at fixed alphas, so they work on glass and on solid. Our tint sets the contrast floor: `#1C1C1E` at 58% (dark), `#F4F4F6` at 50% (light). A test checks WCAG AA against the measured extremes. Selected rows use primary text only.
- **Solid fallback** when Reduce Transparency or Increase Contrast is on, read when a panel opens.
- **Tool hues** appear in panels only while a tool is live; the settings sidebar keeps them.
- **System font** (San Francisco; Menlo for code) replaces DM Sans, Geist and DM Mono.
- **Menu-bar panel:** 340 pt wide and as tall as its content; one row per tool with its controls. No search field until something is typed. "Turn screen off when idle" shows under a running session.
- **Launcher:** opens small and grows once, on the first key. The filter chips become one scope control (Tab). Items show their system icon. The folder prompt is a quiet line.
- **Clipboard history:** the preview is no longer a card; missing Accessibility offers "Allow Pasting…".
- **Resource figures** are shown only in Settings.
- **Motion:** a 0.12 s window fade by Core Animation, skipped with Reduce Motion.

## Alternatives considered

### Option A — GPUI's `WindowBackgroundAppearance::Blurred`
- **What:** The built-in blur.
- **Pros:** No native code.
- **Cons:** Square corners; strips the material's own tint; not Liquid Glass.
- **Why not:** One native view does more with less.

### Option B — An 80% tint
- **What:** The design study's estimate before measuring.
- **Pros:** Safe over anything.
- **Cons:** Looks like a flat grey panel.
- **Why not:** The glass darkens (or lightens) the backdrop itself, so 58% / 50% already passes.

### Option C — Glass for each control or card
- **What:** Glass buttons and rows, as in Control Center.
- **Pros:** Closest to Apple's controls.
- **Cons:** GPUI cannot draw materials per element; Apple advises against stacking glass.
- **Why not:** One sheet per window.

### Option D — Remove search and the feed tabs from the menu-bar panel
- **What:** The design study's proposal: leave search to the launcher.
- **Pros:** Simpler.
- **Cons:** Old dictations and shots would have no quick way back; users without the launcher lose search.
- **Why not:** Search stays hidden until typed; the tabs stay.

## Consequences
- Good: looks at home on macOS 26 and later; no new crate; smaller binary; Kestrel itself does no blur work.
- Bad / tradeoffs: window-server cost while a panel is open; the Stitch fonts are gone.
- Risks: Apple may change how its glass renders, or a user's transparency setting may; re-measure the two extremes on a major macOS release. The macOS 14–15 path was not run.

## Revisit when
- GPUI offers native materials, or a new macOS changes the measured extremes.

## Sources
- https://developer.apple.com/design/human-interface-guidelines/materials
- https://developer.apple.com/documentation/technologyoverviews/adopting-liquid-glass
- https://developer.apple.com/documentation/appkit/nsglasseffectview ; SDK header `NSGlassEffectView.h`
- https://www.nngroup.com/articles/liquid-glass/
