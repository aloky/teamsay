# TeamSay — design system

The layout follows **novo-auto** (the same author's iOS app): near-black page, nested
dark cards, coloured icons in tinted circles, generous corner radii, large bold numbers.
Sizes are converted from its 3× iPhone screenshots to desktop pixels at 100 % scale and
slightly tightened for a desktop window.

The colours are shared by the client, the logo and the site (`site/`): black and neutral
greys, an orange accent, white main buttons.

## Colours

### Surfaces (darkest → lightest)
| Token | Hex | Role | TeamSay use |
|---|---|---|---|
| `bg` | `#0E0E0E` | page background | window background |
| `section` | `#1A1919` | outer section cards, sheets, list rows on sub-pages | panels, section cards |
| `nav` | `#242323` | round header buttons | round icon buttons, control bar |
| `row` | `#242323` | tiles and rows inside a section | channel/user rows, tiles |
| `pill` | `#2B2A2A` | period selector pill | dropdown pills, status pill |
| `raised` | `#302F2F` | row inside a bottom sheet, secondary button | secondary buttons, inputs |
| `control` | `#3F3E3E` | "+" buttons, inactive chart bars, progress tracks | small controls, tracks |
| `line` | `#363535` | chart grid lines | separators (use sparingly) |

### Accent
| Token | Hex | Use |
|---|---|---|
| `accent` | `#FF6A00` | selected tab, toggle on, joined channel, focus ring |
| `on_accent` | `#0E0E0E` | text and icons on `accent` |
| `accent_text` | `#FFFFFF` | label on a tinted fill |
| `accent_deep` | `#C74600` | darker orange fills |
| `accent_tint` | `#45200A` | highlighted card (selected channel) |
| `accent_circle` | `#4A2204` | orange icon circle |

### Semantic colours (glyph / circle / card)
| Meaning | Glyph | Icon circle | Card / chip | TeamSay use |
|---|---|---|---|---|
| green | `#10B866` | `#153A28` | card `#14291F`, chip border `#17402B` | speaking, good connection |
| blue | `#3186FF` | `#0C2458` | card `#101D3D`, track `#1B2C55` | info, voice/codec, progress |
| orange | `#F8BD14` | `#453813` | — | admin/moderator, warnings |
| red | `#FF5A59` | `#471D1E` | — | mute, deafen, errors, ban |
| grey | `#99A0AD` | `#302F2F` | — | offline, neutral |

### Text
| Token | Hex |
|---|---|
| `text` | `#FFFFFF` (titles may use `#FFFFFF`) |
| `text_secondary` | `#B5B5B5` |
| `text_section` | `#99A0AD` (section labels like "Overdue") |

### Toggles
On: track `accent`, knob `#FFFFFF`. Off: track `#343436`, knob `#8A8A8A`.

## Typography
novo-auto uses SF Pro, which may only be used on Apple platforms. TeamSay ships
**Inter** (SIL OFL 1.1, Cyrillic included): Regular, SemiBold, Bold.

| Role | Size | Weight | Example |
|---|---|---|---|
| Large title | 28 | Bold | server name ("BMW 3 Series") |
| Hero number | 44 | Bold, decimals 18 | channel population, ping |
| Section title | 17 | SemiBold | "Channels", "Connection" |
| Row title | 15 | SemiBold | channel or user name |
| Body | 14 | Regular | settings text |
| Secondary | 13 | Regular, `text_secondary` | "4 people", "24 ms" |
| Tab / small label | 12 | SemiBold | control bar labels |

## Shape and spacing
| Token | Value |
|---|---|
| Page margin | 16 |
| Gap between sections | 12 |
| Gap between rows/tiles | 6 |
| Section padding | 12 (header 14) |
| Section radius | 22 |
| Row / tile radius | 16 |
| Hero card radius | 22 |
| Pills, buttons, chips, progress bars | fully rounded |
| Round icon button | 36 |
| Icon circle in rows | 36 (glyph 18) |
| Row height | 52–56 |
| Progress bar height | 4 |

## Components
- **Section card**: `section` fill, radius 22, header = coloured glyph + section title,
  optional pill or round button on the right. Rows/tiles inside use `row` fill: the
  nesting (darker frame, lighter content) is the defining look.
- **Hero card**: `accent` fill, `on_accent` text, big bold number with smaller suffix.
- **Stat tiles**: three across, `row` fill, value on top (20 SemiBold), coloured glyph +
  secondary label below.
- **Tinted cards**: green/blue card fills with matching icon circle, title, big value,
  chip with coloured border, thin progress bar.
- **List row**: icon in tinted circle (left), title + secondary line, value right-aligned.
- **Primary button**: white fill, `on_accent` SemiBold text, fully rounded, full width
  where it ends a flow. **Secondary button**: `raised` fill, `text`.
- **Round icon button**: `nav` fill, white glyph.
- **Pill selector**: `pill` fill, secondary glyph + text + chevron.
- **Control bar**: floating rounded bar (`nav`), active item highlighted with a lighter
  pill and `accent_text` label; a separate round button on the right (novo-auto's mic
  button) — in TeamSay it is push-to-talk.

## TeamSay mapping (PRD §6), TeamSpeak-like layout
- **Menu bar**: Connections, Bookmarks, Me (mute/deafen), Settings, Help.
- **Toolbar**: round buttons — connect/disconnect, microphone, headphones (red circle
  when off), bookmark, settings; status pill on the right (`● Server · 24 ms`).
- **Centre**: section card with the tree: server → channels → users. Rows highlight on
  hover (`raised`), selection uses `accent_tint`; the joined channel's glyph is `accent`.
  Users: green dot while speaking, red microphone/speaker glyphs when muted/deafened.
- **Right**: info card for the selection (server, channel or user) with key–value rows;
  primary white button "Join channel".
- **Bottom**: chat card with pill tabs (server / current channel), log and input;
  status bar (`nav`) with ping, loss, users and the push-to-talk state.

## Desktop differences from the reference
- No iOS status bar; blur/translucency of the floating nav is not reproduced (egui has no
  backdrop blur) — the bar is opaque `nav`.
- Hover states are added (rows lighten by one step: `row` → `raised`), which a touch app
  does not have.
- Keyboard focus is shown with a 2 px `accent` outline (PRD §6 accessibility).

## Implementation
`apps/desktop`: tokens in `src/theme.rs`, components in `src/widgets.rs`, main window in
`src/app.rs`. Layout follows TeamSpeak (menu bar, toolbar, server → channel → user tree,
info panel for the selection, chat/log with server and channel tabs, status bar with ping
and push-to-talk state); colours, type and shapes follow this document. No TeamSpeak
assets or branding are used. Fonts: Inter 4.1 (OFL, replaces SF Pro), icons: Phosphor Fill, with the
Bold weight for stroke-only glyphs (plus, dots, caret, waveform). Icons use their own
font families: Inter has glyphs in the Private Use Area that would shadow them.
