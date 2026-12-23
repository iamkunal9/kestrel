# 0075. Visual overhaul: fill instead of borders, one hue per tool, a shared action bar, launcher suggestions and ⌘K actions

- **Status:** Accepted (panel layout and hues amended by 0076)
- **Date:** 2026-12-23
- **Amends:** 0006 (layout and components), 0046 (hairlines), 0047 (primary button, icon colour), 0073 (launcher layout)

## Context
The user found the UI "too basic" and asked for a redesign informed by Raycast and similar apps. An audit of our own windows found:
- a border around almost every element, often nested (card, button, list, keycap);
- a monospaced font for most secondary text, including plain sentences;
- every tool drawn in the same grey, so nothing could be found by glance;
- three different headers and footers for three windows that work the same way;
- a launcher that opened empty and advertised a ⌘K menu that did not exist;
- internal wording ("Phase 3b", "GPUI Metal Renderer", "Ring Buffer").

What the sources say:
- Raycast enlarged its search field and result icons because search is central, and moved actions into one bottom bar because new users missed the hidden ⌘K panel; showing shortcuts there teaches them.
- Linear softened and removed separators ("structure should be felt not seen"), dimmed navigation, and cut down on icons and their colours.
- Apple's HIG keeps popovers for functions too complex for a menu.

## Decision
- **Fill, not borders.** Cards, lists, buttons and chips are soft fills with a larger radius. Hairlines remain only between the search header, the body and the action bar, and between settings rows. Their contrast is lower.
- **One muted hue per tool**, on its icon tile only: amber (Keep Awake), rose (Voice), violet (Capture), teal (Clipboard), slate (everything else). Selection, switches and buttons stay graphite (ADR-0047). A test keeps white glyphs at 3:1 or better.
- **Shared chrome** in `kestrel-ui`: `search_header`, `action_bar` + `bar_action`, `filter_chip`, `card_header`, `tool_tile`, `switch`, and `keycap` with one cap per key. The launcher, popover and quick paste all use them.
- **Type:** the search field is 17 px; monospace is kept for code only.
- **Primary buttons** use the strongest graphite mark (near-white in dark mode, near-black in light).
- **Launcher:** before typing, it lists the most opened items (existing frecency data) and a few Kestrel commands. ⌘K opens an actions menu: Open, Show in Finder (⌘↵), Copy Path (⇧⌘C), Copy Name.
- **Popover:** ↵ with an empty search runs the main action shown in the bar (Paste Latest). The Capture card gains Screen and drops the disabled Scroll button; the Clipboard card gains a Record copies switch.

## Alternatives considered

### Option A — Translucent windows (NSVisualEffectView, `WindowBackgroundAppearance::Blurred`)
- **What:** Blur what is behind the panels, as Raycast and Control Center do.
- **Pros:** The most native look.
- **Cons:** GPUI adds the blur as a square view behind our rounded corners; text contrast then depends on the wallpaper (ADR-0046, Option B).
- **Why not:** Not checked on screen in this change. Worth its own trial.

### Option B — A single brand accent across the UI
- **What:** Colour buttons, selection and links.
- **Pros:** Stronger identity.
- **Cons:** The user rejected loud accents (ADR-0047).
- **Why not:** Hue on tool icons gives recognition without it.

### Option C — Adopt a component library (gpui-component)
- **What:** Use its widgets and theme.
- **Pros:** Ready-made controls.
- **Cons:** A large dependency (ADR-0003) and a generic look.
- **Why not:** Eight small functions cover what we need.

## Consequences
- Good: one visual language; new modules get it from the shared components; no new dependency.
- Bad / tradeoffs: the Stitch screens no longer match the app; `design/stitch/` stays as the original brief.
- Risks: ↵ in an empty popover now pastes the latest clip; the bar says so.

## Revisit when
- The user wants translucency, or a new tool needs a hue.

## Sources
- https://www.raycast.com/blog/a-fresh-look-and-feel
- https://www.raycast.com/blog/the-new-raycast
- https://linear.app/now/behind-the-latest-design-refresh
- https://developer.apple.com/design/human-interface-guidelines/the-menu-bar (search excerpt only)
