# Changelog

What is new in every version, for the people who use it. The text of a version is also the text of its [release](https://github.com/aloky/teamsay/releases).

## 0.11.0 - 2026-12-28

Nobody between you and your friends, not even the server. This version and older ones do not understand each other. If you have a server of your own, update it first, with the button in the old app or on its computer; then everybody updates the app.

### New

- **End-to-end encryption.** Voice and chat are encrypted on your computer and opened only by the people they are for. Whoever runs the server, ours for the public lobbies included, cannot hear or read them. It is always on.
- **Safety code.** To be sure that nobody is in between, open a person’s menu and compare the code with them, in person or in another messenger. If somebody else comes under the name of a person you have compared codes with, TeamSay warns you.

### Improved

- **The server of the public lobbies is known from the start.** Nobody can take its place, not even the first time you connect. For other servers an invite link does the same.

### Good to know

- The server still sees who is online, in which channel and when somebody speaks. A dishonest one could pretend to be your friend to you, and you to your friend: comparing the safety code shows that. Nobody from outside has reviewed the encryption yet.

## 0.10.0 - 2026-12-26

Play with friends without a server of your own. This version works with servers from 0.2.0 on.

### New

- **Public lobbies.** Click “Create a lobby” on the first screen, give it a name and, if you like, a password. You are its owner at once: rooms, roles and moderation work as on any server. Friends join from the list or with your invite link. When everybody has left, the lobby disappears.
- **Who is talking now.** The first screen shows the five newest lobbies and how many people are in each, live. “Find a lobby” shows all of them and searches by name.
- **Only for your friends.** Switch off “Show it to everybody” and only those who get the link from you find the lobby.

### Improved

- **Round corners while you scroll.** Rooms, chat, menus and the first screen are no longer cut off straight where they go on beyond the edge: the corners there are round, like those of the cards.

### Good to know

- The lobbies are on a server that we run, saypublic.novo.kg. The app asks it for the list while you look at the first screen; your nickname and your own servers are not part of that. As on any server, the connection is encrypted, but whoever runs the server could technically hear the voice. For private talks, run your own.

## 0.9.0 - 2026-12-26

Voices that hold together on a bad network, and a new look. This version works with servers from 0.2.0 on.

### New

- **The logo is alive.** On the first screen it flows, blinks, looks at your pointer and hops when you click it. Your avatar and three others talk around it. It rests while the window is in the background, or when your system is set to show less movement.
- **More on the first screen.** A greeting, your servers, and the settings within reach.

### Improved

- **Fewer chopped words on a bad network.** TeamSay now adapts to each voice: when packets come unevenly, as on Wi-Fi or mobile networks, it waits a little longer instead of dropping them, and gets quicker again once the network is steady. In our test on an uneven network, about nine times fewer pieces of speech had to be repaired.
- **New menus.** Lines are gathered in groups with coloured icons and show the current setting: nickname, microphone, language. The server menu shows who is online, ping and loss.
- **Less work for your computer.** On Windows only the parts of the window that change are drawn again, and the sound wakes the processor less often.

### Fixed

- After a short break of the network, a voice could stay delayed until its owner paused. It catches up at once now.
- On a Mac, an update no longer takes away the permission for the push-to-talk key.

## 0.8.1 - 2026-12-26

Sound that starts on a Mac and comes back by itself. This version works with servers from 0.2.0 on.

### Improved

- **Sound comes back by itself.** When a headset is switched off, unplugged or changes the way it works, TeamSay starts the sound again as soon as it can, on Windows and on the Mac. Before, you stayed connected but nobody heard you, without a word about it. If it does not work, TeamSay says so once and keeps trying.
- On a Mac, TeamSay no longer changes the sample rate of your speakers or headphones for all other programs.

### Fixed

- **"Audio did not start: Sample rate update timed out" on a Mac.** The sound did not start with speakers and headphones that do not switch to 48 kHz, as Bluetooth headsets with their microphone on.
- The microphone check says when its device was disconnected, instead of going silent.

## 0.8.0 - 2026-12-26

Another face, no echo, less to press. This version works with servers from 0.2.0 on.

### New

- **Choose another avatar.** Open the gear, then "Nickname and avatar", and swipe through the row until you like one, or press "Random avatar" and let it spin. Everybody sees it at once, on every server you use. The server and the others need 0.8.0 for that; older versions show the usual one.
- **No more echo.** What your speakers play is taken out of what your microphone hears, so people with speakers no longer send everybody's words back. On for everybody; a switch in "Microphone and sound" turns it off.
- **Everybody equally loud.** Quiet people are played louder and loud ones quieter. The volume you have chosen for somebody comes on top. A switch turns it off.
- **Sounds when people come and go.** Two soft notes up: somebody has come into your channel; two down: somebody has left it. Useful while a game covers the window. A switch turns them off.

### Improved

- **The Mac app opens without a fight.** It is signed and checked by Apple now, so macOS no longer blocks it. After this update macOS asks once more for the microphone, for Accessibility and for your key in the keychain.
- **Settings work at once.** There is no "Save" any more: a switch, a device or an avatar takes effect as soon as you choose it. Only a new nickname has a button.
- **An easier start.** The first screen asks for the invite link, a nickname and an avatar. Later only the link is left.
- **A tidy server menu.** Channels, passwords, roles, bans and the audit log are together under "Manage the server".
- **Roles in one step.** Choose what a role is: member, moderator or administrator. The single permissions are there for those who want them.
- **Many more avatars.** Ten new shapes, among them a heart, a star, a rabbit and a cloud, and the dark middle has a shape of its own now, with eight kinds of eyes: 3200 characters instead of 10, in all colours. Your usual avatar may look different after the update.
- A new avatar jumps out in place of the old one.
- **Notices tell more and look better.** Each one shows who it is about, what happened and where: for example who came to you from which channel. They slide in, make room for each other and slide out. Errors stay longer.
- **Voices are visible.** The outline of an avatar turns orange while its owner talks. It flows, and grows and shrinks with the voice.
- A message shows up as a notice while the chat is closed.
- **Updates are signed.** From this version on the app and the server install only releases signed with the TeamSay key. Files replaced on the way or on the release page are refused.
- **Your key is harder to give away.** TeamSay says what it is worth before it copies it, keeps it out of the clipboard history, and takes it out of the clipboard after a minute.
- The buttons at the top are easier to see, and the one for leaving the server is red.
- The files say who made them: the properties of the Windows programs and the information of the Mac app name novo.kg.

## 0.7.1 - 2026-12-26

Buttons say what they do. This version works with servers from 0.2.0 on.

### New

- **Change your nickname while you are connected.** Everybody sees the new one at once. The server has to be 0.7.1 too; an older one shows it when you connect again.

### Improved

- **The server and your own settings are apart.** The three dots are about the server: invite, channels, roles, bans, disconnect. The gear is about you and the app: nickname, microphone and sound, language, your key.
- **Leaving is not quitting.** "Disconnect from the server" stays in the app, "Quit TeamSay" closes it. The first time you close the window, TeamSay asks whether to keep running next to the clock.
- **Who hears nobody is not heard.** Turning the sound off turns the microphone off too; with the sound it returns to what it was. Turning on the microphone brings back both.
- Minimizing puts the window on the taskbar, like everywhere else. Hiding it in the tray is a setting.
- When somebody walks through several rooms, you see one notice, not a pile of them.

### Fixed

- Messages of one server were still in the chat after connecting to another one.

## 0.7.0 - 2026-12-26

Things move instead of jumping. This version works with servers from 0.2.0 on.

### New

- **Smooth movement.** The room you enter opens, the one you leave closes, and people glide from room to room. The chat and the channels come from the side, tabs and notices change softly. It takes about a third of a second and nothing is drawn after that. If your system is set to show less movement, TeamSay does too.

### Fixed

- Icons stood to the side of the middle of their buttons, most of all the microphone.

## 0.6.0 - 2026-12-26

The server updates with one click too. This version works with servers from 0.2.0 on.

### New

- **Update the server from the app.** When there is a new version, the owner sees it in the menu and presses one button. The server saves its data, downloads and checks the new version and starts again; everybody comes back after a few seconds. If the new version does not start, the old one returns with its data. This is for Linux servers installed with our command: run that command once more to get this version, from then on the button does it. In Docker and on Windows the app says that there is a new version and where to read how to get it.

### Improved

- The server also stops cleanly when a container is stopped with SIGTERM.
- `teamsay-server restore --replace` also works when the database that is there is ruined.

## 0.5.0 - 2026-12-26

Others hear you, not your fan. This version works with servers from 0.2.0 on.

### New

- **Noise suppression.** Takes away fans, hiss and most of the keyboard. It runs on your own computer and is on from the start; turn it off under Settings → Noise suppression, for example to play music.
- **Server for 64-bit ARM**: a Raspberry Pi with a 64-bit system and cheap ARM servers. The install command and the Docker image are the same as before and pick the right one. We have not tried it on a real Raspberry Pi yet, so tell us how it works on yours.
- **An owner token of your own choice** for control panels such as Dokploy: the server takes it from `TEAMSAY_OWNER_TOKEN` until it has an owner.

### Improved

- With noise suppression on, "When I talk" opens the microphone for a voice and hardly ever for the keyboard.

### Fixed

- On Windows an update no longer leaves the old version behind as `TeamSay.old`.

## 0.4.0 - 2026-12-26

The Mac app catches up, and a server is easy to move. This version works with 0.2.0 and 0.3.0 servers.

### New

- **Invite links open the Mac app.** Press the button on the invite page, nothing has to be copied any more.
- **Update with one click on a Mac.** This version is the last one to download by hand. TeamSay has to be in Applications. After an update macOS asks once more for the microphone and, for the push-to-talk key, for Accessibility.
- **Server in Docker.** The image is `ghcr.io/aloky/teamsay-server`, for 64-bit x86.
- **Backup of a server in one file.** `teamsay-server backup` saves channels, roles, people and the server's key while the server is running, `teamsay-server restore` brings it back, here or on another computer. Everybody's app sees the same server. The install script does it with `--restore`.

### Fixed

- The server's install script no longer offers an owner token when the server already has an owner.

## 0.3.0 - 2026-12-26

Getting in is easier. This version works with 0.2.0 servers.

### New

- **Invite links.** ⋯ → Invite friends copies a link. A friend opens it, presses one button and is on your server. On a Mac the link is pasted instead of the address. The server's install script prints such a link too.
- **Update with one click** on Windows. The app says when there is a new version, downloads it, checks it and starts again. Turn it off under Settings → Look for updates.
- **The microphone opens when you talk.** Choose "When I talk" in the settings and set how loud that is.
- **Microphone check.** Hear yourself the way others would, before you connect.
- **Volume of every person.** Tap someone and move the slider, from silent to twice as loud.
- **Overlay over games** on Windows: who is talking, in a corner of the screen. The game has to run in a borderless window. Off until you turn it on. It is new and has not been tried in many games, so tell us how it works in yours.
- **Your key on another computer.** ⋯ → My key… copies it, so you stay the same person there, with your role.

### Improved

- The first start asks for a nickname and an invite, and offers the microphone check.
- When you are alone on a server, the way to invite friends is on the screen.

## 0.2.0 - 2026-12-26

Update the server and the clients together: this version speaks a newer protocol.

### New

- **Your own roles.** Make any roles, give them a name, a colour and permissions, and choose which one newcomers get.
- **Channels for some roles only.** Everyone sees a closed channel, only the chosen roles enter it.
- **Passwords** for the server and for single channels. You type a password once; the server asks again only after it changes, or, for a channel, after the server restarts.
- **Channel settings.** 24 icons, a limit of people, and the order in the list.
- **AFK channel.** No voice in it, and the server can move people there when they have been away for a while.
- **Server command** `set-password`, in case nobody can do it from the app.

### Improved

- Passwords are stored as Argon2id hashes, and guessing them is slowed down.
- Channels, roles and the owner of a 0.1.0 server are kept when it is updated.

## 0.1.0 - 2026-12-26

The first public version.

- **Voice channels and chat**, for the channel or for the whole server.
- **Push-to-talk** that works while a game is open, or an open microphone.
- **A light client** for Windows and macOS: on Windows one 11 MB file and a few megabytes of memory. Close the window and keep talking from the tray.
- **Your own server** on Linux with one command, or on Windows.
- **Moderation**: administrators and moderators, server mute, kick, timed bans, audit log.
- **A key instead of a password** for your identity, and an encrypted connection to the server with TLS 1.3.
- **Ten languages**, English by default.
