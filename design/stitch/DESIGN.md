---
name: "QuipBar Design System"
description: "Crisp utilitarian macOS menu bar utility system combining clipboard history, voice dictation, and screenshot capture."
---

## Overview

QuipBar is a native, ultra-lightweight Rust + GPUI macOS menu bar utility combining clipboard history, voice dictation, screenshot capture, and Keep Awake in one compact popover. The aesthetic is **Crisp Neutral Minimalism**—clean zinc/paper surfaces, 1px hairline dividers, and tight keyboard shortcut badges with zero visual bloat.

## Colors

The palette uses a deep **Graphite** primary (`#091426` / `#1E293B`) paired with a **Cobalt Steel** accent (`#002367` / `#2563EB`) on pure neutral paper surfaces (`#FBF8FA`, `#F5F3F4`, `#FFFFFF`).

- **Primary:** Deep Graphite anchors primary triggers, active tool states, and selected shortcut pills.
- **Secondary:** Cool Neutral Slate supports segmented controls, filter chips, and subtle hover states.
- **Tertiary (Cobalt):** Highlights active capture and recording accents.
- **Surface Hierarchy:** Pure white (`surface-container-lowest`) surfaces sit atop soft neutral paper (`surface`, `surface-container-low`) separated by 1px `outline-variant` hairlines.

```yaml
colors:
  accent-cobalt: "#2563EB"
  light:
    primary: "#091426"
    on-primary: "#FFFFFF"
    primary-container: "#1E293B"
    on-primary-container: "#8590A6"
    secondary: "#5B5E67"
    on-secondary: "#FFFFFF"
    secondary-container: "#DFE2ED"
    on-secondary-container: "#181C23"
    tertiary: "#00113B"
    on-tertiary: "#FFFFFF"
    tertiary-container: "#002367"
    on-tertiary-container: "#DBE1FF"
    error: "#BA1A1A"
    on-error: "#FFFFFF"
    error-container: "#FFDAD6"
    on-error-container: "#93000A"
    background: "#FBF8FA"
    on-background: "#1B1B1D"
    surface: "#FBF8FA"
    surface-dim: "#DCD9DB"
    surface-bright: "#FBF8FA"
    surface-container-lowest: "#FFFFFF"
    surface-container-low: "#F5F3F4"
    surface-container: "#F0EDEF"
    surface-container-high: "#EAE7E9"
    surface-container-highest: "#E4E2E3"
    on-surface: "#1B1B1D"
    surface-variant: "#E1E2E9"
    on-surface-variant: "#45474C"
    outline: "#75777D"
    outline-variant: "#C5C6CD"
    inverse-surface: "#303032"
    inverse-on-surface: "#F3F0F2"
    inverse-primary: "#BCC7DE"
  dark:
    primary: "#BCC7DE"
    on-primary: "#263143"
    primary-container: "#1E293B"
    on-primary-container: "#8590A6"
    secondary: "#C3C6D1"
    on-secondary: "#2C3038"
    secondary-container: "#454952"
    on-secondary-container: "#DFE2ED"
    tertiary: "#B4C5FF"
    on-tertiary: "#002A78"
    tertiary-container: "#002367"
    on-tertiary-container: "#DBE1FF"
    error: "#FFB4AB"
    on-error: "#690005"
    error-container: "#93000A"
    on-error-container: "#FFDAD6"
    background: "#131315"
    on-background: "#E4E2E3"
    surface: "#131315"
    surface-dim: "#131315"
    surface-bright: "#39393A"
    surface-container-lowest: "#0E0E0F"
    surface-container-low: "#1B1B1D"
    surface-container: "#1F1F21"
    surface-container-high: "#2A2A2B"
    surface-container-highest: "#353536"
    on-surface: "#E4E2E3"
    surface-variant: "#45474C"
    on-surface-variant: "#C5C6CD"
    outline: "#8F9097"
    outline-variant: "#45474C"
    inverse-surface: "#E4E2E3"
    inverse-on-surface: "#303032"
    inverse-primary: "#545F73"
```

## Typography

QuipBar pairs **DM Sans** for compact, geometric headings and action labels, **Geist** for crisp UI body copy and clipboard previews, and **DM Mono** for keyboard shortcut keycaps, timestamps, and code snippets.

```yaml
typography:
  display-lg:
    fontFamily: "DM Sans"
    fontSize: 36px
    fontWeight: 700
    lineHeight: 42px
    letterSpacing: -0.5px
  display-lg-mobile:
    fontFamily: "DM Sans"
    fontSize: 28px
    fontWeight: 700
    lineHeight: 34px
    letterSpacing: -0.25px
  headline-lg:
    fontFamily: "DM Sans"
    fontSize: 22px
    fontWeight: 600
    lineHeight: 28px
    letterSpacing: -0.3px
  title-lg:
    fontFamily: "DM Sans"
    fontSize: 16px
    fontWeight: 600
    lineHeight: 22px
    letterSpacing: -0.15px
  title-md:
    fontFamily: "DM Sans"
    fontSize: 14px
    fontWeight: 600
    lineHeight: 20px
    letterSpacing: -0.1px
  body-md:
    fontFamily: "Geist"
    fontSize: 13px
    fontWeight: 400
    lineHeight: 19px
    letterSpacing: 0px
  body-sm:
    fontFamily: "Geist"
    fontSize: 12px
    fontWeight: 400
    lineHeight: 17px
    letterSpacing: 0px
  label-lg:
    fontFamily: "DM Sans"
    fontSize: 13px
    fontWeight: 500
    lineHeight: 18px
    letterSpacing: 0px
  label-sm:
    fontFamily: "DM Sans"
    fontSize: 12px
    fontWeight: 500
    lineHeight: 14px
    letterSpacing: 0.2px
  mono-sm:
    fontFamily: "DM Mono"
    fontSize: 12px
    fontWeight: 500
    lineHeight: 14px
    letterSpacing: 0px
```

## Layout & Spacing

The macOS desktop frame hosts a top system menu bar with an anchored 420px–440px popover command deck. Inside the popover, a 4px base unit governs tight utility rhythm: 12px outer padding, 8px–12px card gutters, and 8px row gaps so 4–5 recent items stay scannable without crowding.

```yaml
spacing:
  gutter-xs: 4px
  gutter-sm: 8px
  gutter-md: 12px
  gutter-lg: 16px
  gutter-xl: 24px
  section: 32px
  page-margin: 16px
```

## Elevation & Depth

QuipBar uses **Low-Contrast Outlines** paired with a single crisp ambient shadow on the floating popover shell. Inside the popover, hierarchy relies on 1px `outline-variant` borders and tonal surface steps (`surface-container-lowest` cards over `surface-container-low` backgrounds) rather than heavy drop shadows.

## Shapes

A **Crisp Utilitarian** shape language: 12px outer popover shell, 8px action and item cards, and 6px buttons, segmented tabs, and keyboard shortcut keycaps.

```yaml
rounded:
  sm: 4px
  DEFAULT: 6px
  md: 8px
  lg: 12px
  xl: 16px
  full: 9999px
```

## Motion & Micro-interaction

Interactions feel immediate, like a native macOS utility. Hover and focus transitions resolve in 100ms, while popover open and tab switches decelerate cleanly in 180ms.

```yaml
motion:
  state-change:
    duration: 100ms
    delay: 0ms
    timingFunction: ease-out
  surface-enter:
    duration: 180ms
    delay: 0ms
    timingFunction: cubic-bezier(0.2, 0, 0, 1)
  surface-exit:
    duration: 120ms
    delay: 0ms
    timingFunction: cubic-bezier(0.3, 0, 1, 1)
```

## Voice & Content Strategy

- **Tone of voice:** Direct, technical, and calm. Labels name the exact action and shortcut without marketing fluff ("Start Dictation", "Capture Area", "Paste Latest").
- **Capitalisation:** Sentence case for list items, descriptions, and empty states; Title Case for short action triggers and tab labels.
- **Numbers & shortcuts:** Use macOS modifier symbols (`⌘`, `⌥`, `⇧`, `↩`) in monospace keycaps and relative timestamps (`2m ago`, `14m ago`) with `tabular-nums`.

## Components

Component implementations live as individual HTML sticker sheet files in
`components/`. Each file contains the canonical, styled HTML components with
`<!-- COMPONENT: name -->` comment markers. Read each file before use.

- **Badge** → `@components/badge.html` — `badge-numeric`, `badge-dot`
- **Button** → `@components/button.html` — `button-primary`, `button-icon`, `button-with-icon`
- **Card** → `@components/card.html` — `card-elevated`, `card-action`, `card-interactive`, `card-interactive-2`
- **Searchbar** → `@components/searchbar.html` — `searchbar-standard`, `searchbar-with-suggestions`
- **Tabs** → `@components/tabs.html` — `tabs-horizontal`, `tabs-with-icon`
