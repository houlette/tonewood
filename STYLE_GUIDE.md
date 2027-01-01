This specification synthesizes the strongest design principles from Figma (spatial density), Linear (speed & low-noise execution), Craft (warmth & tactile polish), and DaVinci Resolve (mode-based complexity management) into a concrete standard you can use to evaluate screens and PRs.

1. Architecture & Workspace Modes (from DaVinci Resolve + Figma)

Instead of cramming every tool into one permanent dashboard, separate distinct mental models into dedicated views while keeping the underlying data live.

⚬ Mode-based pages over cluttered drawers: If a user switches between creating, organizing, and exporting/analyzing, give each phase its own docked layout (like Resolve's Edit / Color / Fairlight pages). Hide irrelevant inspectors automatically.
⚬ Three-zone spatial invariant: Anchor the app around a predictable Navigation/Asset Pane (left), Primary Canvas/Document (center), and Context Inspector (right). Never let primary content jump horizontally when panels toggle.
⚬ Quiet chrome, active canvas: Keep sidebars, toolbars, and window chrome low-contrast and desaturated so the user’s actual work (media, text, nodes, data) carries the highest visual weight.
⚬ Persistent spatial memory: Remember zoom levels, scroll offsets, collapsed panel states, and selected tabs per workspace or document across restarts.

2. Latency, Motion & State (from Linear)

Treat responsiveness as a core aesthetic property, not an engineering afterthought.

⚬ Optimistic UI by default: State changes (toggles, renames, reordering, filtering) must update the UI immediately on the client and reconcile asynchronously. Roll back gracefully only on real errors.
⚬ Zero layout shift: Reserve space for icons, status badges, and async previews. Opening a menu, hovering a row, or updating a label should never push sibling elements around.
⚬ Micro-motion with a 150ms ceiling: Reserve animations for spatial orientation (sliding a drawer, expanding a group, switching views). Avoid decorative bounces or slow fades on frequently repeated actions; respect prefers-reduced-motion.
⚬ Skeleton-free local transitions: Switching between cached views or sidebar tabs should be instantaneous—never flash a loading spinner for data that is already in memory or local storage.

3. Keyboard Ergonomics & Command Grammar (from Linear + Figma)

Every power workflow should be reachable without touching the mouse, while remaining discoverable to new users.

⚬ Single command grammar: The Command Palette (⌘K / Ctrl+K), right-click context menus, top menu bar, and keyboard shortcuts must use the exact same verbs, nouns, and icons (e.g., if it’s "Duplicate" in the menu, don’t call it "Clone" in the palette).
⚬ Visible shortcuts on hover and menus: Show keybindings directly inside tooltips and menus (Rename  R, Filter  F) to teach muscle memory organically.
⚬ Predictable focus rings: Never strip focus outlines without replacing them with a crisp, high-contrast ring. Tab, Arrow keys, Enter, and Esc must behave identically across every modal, list, and popover.
⚬ Esc always retreats one layer: Pressing Esc closes the topmost popover → exits inline editing → clears selection → returns to the parent view.

4. Visual Hierarchy & Density (from Figma + Linear)

Achieve clarity through alignment and typography rather than heavy boxes.

⚬ Earn every border: Prefer subtle surface elevation steps (e.g., #111 sidebar vs. #161616 canvas) and single-pixel hairlines over nested cards with drop shadows.
⚬ Typography-led hierarchy: Rely on 3–4 deliberate type sizes and weight steps (e.g., 12px muted labels, 13px dense UI rows, 15px body/headings) rather than scattering color to signal importance.
⚬ Strict tabular alignment: Use tabular numerals (font-variant-numeric: tabular-nums) for all counts, timestamps, dimensions, coordinates, and metrics so columns stay vertically aligned as values change.
⚬ Progressive disclosure in inspectors: Keep primary rows scannable. Reveal secondary controls (delete, share, copy link, metadata) on hover or inside an overflow menu—except on touch/narrow viewports where they remain accessible.

5. Tactile Polish & Human Warmth (from Craft)

High-density tools can feel sterile; borrow editorial restraint so the app is pleasant to live in for hours.

⚬ Generous breathing room inside content: While chrome and lists should stay tight and scannable, the primary reading, writing, or editing surface deserves comfortable padding and readable line lengths (60–75 characters for prose).
⚬ Purposeful semantic color: Reserve saturated hues exclusively for meaning—selection states, live status, warnings, or media/track color coding (Resolve’s rule). Keep decorative chrome monochrome.
⚬ Rich, native-feeling inline elements: When embedding cards, links, code blocks, or attachments inside content, give them subtle surface contrast, crisp corner radii, and clean internal padding so they feel like physical objects resting on the page rather than raw HTML boxes.
⚬ Graceful empty states: Every empty view or filtered list should explain why it’s empty and offer one direct action (e.g., "No results for 'X' — Clear filter") with zero clutter.

6. Pre-Ship QA Scorecard

Use this quick check before calling a screen or feature "done":

Principle	Pass Criteria
Speed	Core actions feel instant; no layout shift on hover or state change.
Quietness	Can you remove 20% of the borders, dividers, or icons without losing clarity?
Keyboard	Can a user complete the primary workflow from start to finish without a mouse?
Contrast & Scale	Text meets ≥ 4.5:1 contrast; numbers use tabular lining; chrome stays readable in both light and dark modes.
State Memory	Closing and reopening the app restores the user's exact workspace context.