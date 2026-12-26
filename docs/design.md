# TeamSay: design

A small window that works like a phone app: one screen at a time, few functions in sight, the
main actions at the bottom under the thumb, everything else in sheets. Orange on black, shared
with the logo and the site. English, one word: **TeamSay**.

## Screens

- **Start**: the logo, alive, among four characters, one of them the user's, and a greeting. Below,
  saved servers as raised cards and the pages of the settings, or the form for a new server
  (address and nickname; the certificate fingerprint only on request).
- **Channels**: the channel we are in is an open card with its people, four in a row. The
  others are raised "doors": icon, name, who is inside, their characters; a small lock or shield
  before the name if there is a password or only some roles may enter. Below, always in the same
  place: chat, microphone, sound, and one line that says whether we are heard.
- **Chat**: takes the place of the channels. "Everyone" and the channel are two joined
  buttons. Messages are bubbles: ours orange on the right, the others' grey on the left with
  the character and the coloured name; several in a row from one person stay together. Events
  are small and centred, only the last two of a row until asked. The microphone stands beside
  the message field.
- **Two menus**: the dots are about the server, the gear is about the user and the app. "Disconnect
  from the server" leaves the one, "Quit TeamSay" the other; no button just says "Quit".
- **Sheets**: menu, channel, person, settings, questions. A plain card that floats above the edge of
  the window, without lights or gradients. The emblem and the heading stand at the
  left; a question is bigger and in the middle. Below, lines are gathered in flat
  groups: a coloured sign, the text, how it is now, and an arrow if it leads to something else.
  The main action is an orange button, what does harm is a group of its own at the end. Sheets slide up from the bottom and
  close with the cross, a swipe down, a click outside or Esc. The buttons that answer a
  question stay visible however long the rest is.

Research behind it: main actions in the thumb zone, secondary ones in bottom sheets; the state
of the microphone always visible and never by colour alone; leaving the server one click away.

## Buttons

Everything that can be pressed has thickness: a face and a darker side below. While pressed,
the face sinks onto the side and stays there until released. Flat things (rows, bare icons,
people) shrink a little and get lighter instead. Every control reacts to the press.

| Kind | Face / side | Use |
|---|---|---|
| orange | `accent` / `accent_deep` | the main action, the chosen one of joined buttons |
| dark | `BUTTON` / `BUTTON_SIDE` | everything else |
| red | `RED_BUTTON` / `RED_BUTTON_SIDE` | microphone or sound off, ban, delete |

- The chosen one of several joined buttons differs only in colour; it is not sunk.
- A switched on or off microphone stays sunk.
- Fields and lists have the same thickness and dark side; the cursor alone shows the focus.

## People

A character made of the logo: a coloured body, a black front, two eyes. Colour, the shape
of the body, that of the front (twenty each) and the eyes (eight kinds), in any mix, come from the server's permanent number of the user, so they survive a change of
nickname, or from the number of a random one the user has chosen. They are chosen in
a row: the middle one is big, its neighbours smaller, the edges fade; it is swiped, clicked,
turned with the wheel or the arrow keys, and a button sends it spinning. When it changes, the old one
shrinks and the new one jumps out. Eyes closed: muted. Talking: the outline of the character turns orange and flows, the bigger the louder. Signs on the corners: role, microphone or
sound off. The sign of a role has its colour: a crown for the owner, a shield for those who keep
order, a star for the rest, none for the role of newcomers.

Settings have no button to save them: a choice takes effect when it is made. Only what is typed
waits for one.

People are characters, things are rounded squares, actions are circles or wide buttons.

## Notices

Raised cards above the buttons, three at most, the newest is the lowest: a picture, a bold line
saying who or what, and a line saying what happened. A person is their character with a small sign
on the corner; a channel or the server is its icon. Green: it worked; orange: news; red: an error,
shown for 7 seconds instead of 4. The next news of where somebody is, or what they say, replaces
the last one in place. They cannot be pressed (`src/toasts.rs`).

## Motion

What changes its place moves there, so that the eye can follow; nothing moves for its own sake,
except the logo on the start screen.

- A room one enters opens, the one left closes, the people glide between them and to their new
  places when somebody comes or goes. Somebody new grows out of nothing.
- The channels, the chat and the start come from the side with a fade, sheets from below.
- The logo on the start screen (`src/hero.rs`): its outline flows, it blinks and looks at the pointer,
  and hops when clicked; the characters around it talk in turn. 25 frames a second, none while the
  window is in the background.
- The chosen tab changes its colour. Notices come from below, move up for the next one and sink.
- Fast at first, slower at the end, over after about a third of a second (`src/motion.rs`).
  Then no more frames are drawn, except for the logo and voices.
- Off when the system is asked for less movement (Windows: Animation effects, macOS: Reduce
  motion).

## Colours

`src/theme.rs` holds all of them.

| Token | Hex | Use |
|---|---|---|
| `bg` | `#0E0E0E` | window |
| `section` | `#1A1919` | cards, sheets, events in the chat |
| `nav` | `#242323` | a card under the pointer |
| `pill` | `#2B2A2A` | others' bubbles |
| `raised` | `#302F2F` | fields, a row under the pointer |
| `control` | `#3F3E3E` | dark buttons, a pressed row |
| `accent` | `#FF6A00` | main buttons, our bubbles, talking, news |
| `accent_deep` | `#C74600` | their sides |
| `on_accent` | `#FFFFFF` | text and icons on `accent` |
| `green` | `#10B866` | connected |
| `red` | `#FF5A59` | errors |
| `ORANGE` (yellow) | `#F8BD14` | warnings |
| `text` / `text_secondary` / `grey` | `#FFFFFF` / `#B5B5B5` / `#99A0AD` | text |

## Type and sizes

Inter (SIL OFL): SemiBold for names, headings and buttons, Regular for the rest. Headings
17–22, names and buttons 13–15, text 14, secondary 12–13.

Window 360×640, at least 300×440. Margin 12, below the lowest thing 18; cards 18, rows 14, fields 12, sheets 24 px radius,
8 px from the window. Lines of a group 40 px high, their signs 26 px.
Wide buttons 44 px high, the microphone 64 px wide. Scrolled content is cut at the edges and does not
fade. The rooms go on behind the voice buttons as if behind frosted glass, fully out of focus from the middle
of the buttons down, and fade out towards the bottom.

## Icons

Phosphor (MIT): the Fill weight, and Bold for glyphs made of strokes. The fonts contain only
the glyphs listed in `src/icon.rs`. Icons use font families of their own: Inter has glyphs in
the Private Use Area that would shadow them. When cutting a font, keep its left side bearings
(`hmtx`): without them every icon stands to the left; a test in `theme.rs` checks this.

## Pictures

`TEAMSAY_PICTURES=<folder> cargo test -p teamsay-desktop pictures_of -- --ignored` draws every
sheet into that folder, without a window.

## Code

`apps/desktop/src`: `theme.rs` (colours, sizes, fonts), `widgets.rs` (components), `view.rs`
(screens and sheets), `app.rs` (state), `raster.rs` (drawing,
[ADR-0016](adr/0016-drawing-without-a-graphics-driver.md)).
