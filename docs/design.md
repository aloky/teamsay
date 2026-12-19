# Team Say — design system

The desktop client copies the visual language of **novo-auto** (the same author's iOS
app): near-black page, nested dark cards, one lavender accent, coloured icons in tinted
circles, generous corner radii, large bold numbers. Reference screenshots:
`novo-auto/store/screens/raw/ru` (private repository).

All colours below were **sampled from the reference screenshots' pixels**, not estimated.
Sizes are converted from the 3× iPhone screenshots to desktop pixels at 100 % scale and
slightly tightened for a desktop window.

## Colours

### Surfaces (darkest → lightest)
| Token | Hex | Where in novo-auto | Team Say use |
|---|---|---|---|
| `bg` | `#0D0D0D` | page background | window background |
| `section` | `#141414` | outer section cards, sheets, list rows on sub-pages | panels, section cards |
| `nav` | `#1E1E1E` | round header buttons | round icon buttons, control bar |
| `row` | `#202020` | tiles and rows inside a section | channel/user rows, tiles |
| `pill` | `#232323` | period selector pill | dropdown pills, status pill |
| `raised` | `#2A2A2A` | row inside a bottom sheet, secondary button | secondary buttons, inputs |
| `control` | `#363636` | "+" buttons, inactive chart bars, progress tracks | small controls, tracks |
| `line` | `#303030` | chart grid lines | separators (use sparingly) |

### Accent
| Token | Hex | Use |
|---|---|---|
| `accent` | `#9AA2FA` | primary button, hero card, toggle on, active chart bar, selection |
| `on_accent` | `#0B0B0C` | text and icons on `accent` |
| `accent_text` | `#CFD7FF` | active tab label |
| `accent_deep` | `#6471E8` | secondary indigo (avatars, small bars) |
| `accent_tint` | `#272834` | highlighted card (selected channel) |
| `accent_circle` | `#2D2F46` | indigo icon circle |

### Semantic colours (glyph / circle / card)
| Meaning | Glyph | Icon circle | Card / chip | Team Say use |
|---|---|---|---|---|
| green | `#12C76F` | `#1D3E2E` | card `#142D21`, chip border `#143F2A` | speaking, good connection |
| blue | `#4DA3FF` | `#1E2D3D` | card `#1C2835`, track `#27333F` | info, voice/codec, progress |
| orange | `#F5A30A` | `#46381C` (`#3D2E12`) | — | admin/moderator, warnings |
| red | `#FF6259` (bars `#FC6158`) | `#3E2220` | — | mute, deafen, errors, ban |
| grey | `#8E8E93` | `#2E2E30` | — | offline, neutral |

### Text
| Token | Hex |
|---|---|
| `text` | `#F2F2F2` (titles may use `#FFFFFF`) |
| `text_secondary` | `#8E8E8E` |
| `text_section` | `#929298` (section labels like "Просрочено") |

### Toggles
On: track `accent`, knob `#FFFFFF`. Off: track `#343436`, knob `#8A8A8A`.

## Typography
novo-auto uses SF Pro, which may only be used on Apple platforms. Team Say ships
**Inter** (SIL OFL 1.1, Cyrillic included): Regular, SemiBold, Bold.

| Role | Size | Weight | Example |
|---|---|---|---|
| Large title | 28 | Bold | server name ("BMW 3 Series") |
| Hero number | 44 | Bold, decimals 18 | channel population, ping |
| Section title | 17 | SemiBold | "Каналы", "Соединение" |
| Row title | 15 | SemiBold | channel or user name |
| Body | 14 | Regular | settings text |
| Secondary | 13 | Regular, `text_secondary` | "4 участника", "24 мс" |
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
- **Primary button**: `accent` fill, `on_accent` SemiBold text, fully rounded, full width
  where it ends a flow. **Secondary button**: `raised` fill, `text`.
- **Round icon button**: `nav` fill, white glyph.
- **Pill selector**: `pill` fill, secondary glyph + text + chevron.
- **Control bar**: floating rounded bar (`nav`), active item highlighted with a lighter
  pill and `accent_text` label; a separate round button on the right (novo-auto's mic
  button) — in Team Say it is push-to-talk.

## Team Say mapping (PRD §6), TeamSpeak-like layout
- **Menu bar**: Подключения, Закладки, Я (mute/deafen), Настройки, Справка.
- **Toolbar**: round buttons — connect/disconnect, microphone, headphones (red circle
  when off), bookmark, settings; status pill on the right (`● Сервер · 24 мс`).
- **Centre**: section card with the tree: server → channels → users. Rows highlight on
  hover (`raised`), selection uses `accent_tint`; the joined channel's glyph is `accent`.
  Users: green dot while speaking, red microphone/speaker glyphs when muted/deafened.
- **Right**: info card for the selection (server, channel or user) with key–value rows;
  primary lavender button "Перейти в канал".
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
