# Changelog

What changed in each release of ChatCtrl for Linux, newest first. Every release on the [Releases page](https://github.com/VoidedKN0X/ChatCtrl-Linux/releases) has the same notes, with the download and its SHA-256.

This file follows the release list in the app's AppStream metadata (`data/com.vknxworks.ChatCtrl.metainfo.xml`), which is what GNOME Software shows.

## v1.0.40 (2027-01-02)

**Fixed:** comparing emoji with another person could stand still for up to 30 seconds at every step. Now the answer goes out at once.

**Fixed:** "Verify" said that somebody hadn't set up encryption when this phone simply hadn't met them yet; now the server is asked first. And a wrong recovery key gives a plain sentence in your language.

**Fixed:** a chat could open empty, or with only a few messages, when its newest entries are edits, reactions and the like that aren't shown as messages. Now older ones are loaded until the page is full.

**Fixed:** "Media and files" could say "No files yet" although there were older ones, or while your server didn't answer. Now it goes on by itself until it has found them.

**Fixed:** a message could go on saying "Waiting for this message" when the connection broke off just as its key was fetched from your key storage, until you opened the chat again. Now the key is asked for again by itself.

**Improved:** messages that couldn't be sent go out as soon as the server answers again. Before, that could take more than half a minute longer.

**Improved:** when a chat can't be loaded, "Messages not loaded" stands there with a "Try again" button, instead of an empty page. It is also asked for again by itself.

**Improved:** With the phone on its side and the keyboard open, a long title takes one line instead of two, and the field you type in stays in sight in a few more cases.

**Under the hood:** the libraries for the connection to the keyring are up to date. When a server sends ChatCtrl on to another address for push messages or help, that address is no longer told where it came from.

## v1.0.39 (2027-01-01)

**Security update, please install it soon.** The Matrix library that ChatCtrl uses for encryption had six flaws; its developers rate five of them critical. They repaired them in version 0.20.1, which ChatCtrl now uses. One of the six is about comparing by QR code, which ChatCtrl doesn't offer. Nothing else in the app changed.

**What could happen.** Only the server you're signed in to, or someone who has taken it over, could use these flaws. Such a server could step in while you compared emoji, entered your recovery key or asked to verify someone, and could then get hold of your encryption keys and read encrypted messages. It could also hide that a new room is encrypted, so that messages in it were sent without encryption. We don't know of anyone this happened to.

Seen on a PC with the phone's system and a real Matrix server (Synapse) that only that PC could reach, with made-up people: a sign-in made with 1.0.38 opened in 1.0.39 with the app lock on, every old message still readable and the device still verified; encrypted messages in both directions, one of them sent while ChatCtrl was closed; the first message in a newly created room, encrypted in the server's database; emoji compared with another person and with a second device of one's own, matching and not matching, and once at the other person's request; the recovery key, wrong and right; 400 starts, half of them on one processor core and half of them with the app lock on; at rest at most 20 ms of processor time in 30 seconds. On a Fairphone 6, with a made-up server on the phone: the update from 1.0.38 with the app lock on, a wrong and the right PIN, and five locked starts. Not tried: an attack on the old or the new version, signing in with a QR code, calls, a server on the internet, and encryption on the phone itself.

## v1.0.38 (2027-01-01)

**Changing a topic.** The cursor is in the field when the window opens.

**With a keyboard or a screen reader.** The Escape key closes "Room info" and "Chat info" right after they open. The search fields have a name that is read aloud.

**Long messages with large text.** With the text twice as large, or in a narrow window, a long message at the bottom keeps its first and last line. In German, French and Dutch, long words in messages are split where they should be.

**Settings saved for the first time are always kept.** Rarely, a file that was read at the very moment it was first saved counted as unreadable until the next start. That was found in a test, never seen in the app.

Seen on a PC with the phone's system and a made-up server: a topic typed and saved; "Room info" closed with the Escape key; the longest messages in German and French on a screen of 360 points, in normal and double text; 12 pages in German and French on that screen, also with larger text; 400 starts, half of them on one processor core and half of them with the app lock on. On a Fairphone 6: the update from the version before with a PIN, a wrong and the right PIN, and five locked starts. Not seen on the phone itself: the window for the topic.

## v1.0.37 (2026-12-31)

**A film that stays stuck after a jump.** When no picture comes for ten seconds after a jump in a film, ChatCtrl now says "The video stopped." "Try again" goes on from the place you jumped to, with the processor instead of the video chip. A film that was paused stays paused.

**Fixed: a jump in a paused film.** The picture now changes to the new place at once; before, it changed only when you played on.

**Voice messages leave nothing behind.** Files of voice messages left in ChatCtrl's own folder by an earlier run are deleted at the next start. A message still waiting to be sent keeps its sound.

Seen on a PC with the phone's system and a made-up server: a voice message sent while the server was away, ChatCtrl ended and started again: the left file was gone, and the message went out complete once the server was back; every page in German and French on a screen of 360 points; at rest at most 20 ms of processor time in 30 seconds. On a Fairphone 6: the update from 1.0.36 with a PIN, a wrong and the right PIN, three fresh starts, and jumps in a made-up film, playing and paused. The page for a stuck film was seen there with a test build only, playing and paused, because the released version already gives the films known to get stuck to the processor. Not tried: a real server, a real microphone, and a stuck film in the released version.

## v1.0.36 (2026-12-31)

**Fixed: the microphone could stay on.** Since version 1.0.0 the microphone could stay on when you left a chat, or closed ChatCtrl's window, while recording a voice message, until ChatCtrl itself was ended. Nothing was sent: the sound went only into a file in ChatCtrl's own folder on the phone. Now a recording ends when you leave the chat, close the window or the app locks. It isn't kept, and after a lock ChatCtrl says so when you unlock it. Files left by older versions can still be there: ChatCtrl empties that folder whenever the app locks, and otherwise at a start when nothing was added to it for a day.

**Voice messages when the sound service is stuck.** With a sound service that does not answer, ChatCtrl could stand still while starting or ending a voice message. Now it stays usable and says that the microphone couldn't be started, also when there is no microphone. When the sound stops coming in the middle, what was said until then is sent.

**Films that got stuck after a jump.** On the Fairphone 6, small H.264 films of one kind (baseline profile, level 3) showed no picture any more after a jump. The processor now reads those; other H.264 films still use the video chip.

**Screen readers no longer end the app.** When a message with a link in it was changed or went away while a screen reader was on, ChatCtrl could end by itself a moment later. Nothing changes when no screen reader is used.

Seen on a PC with the phone's system and a made-up server: the microphone's connection counted every second after leaving the chat, closing the window and locking (an older build kept it open, this version closed it at once); a sound service missing, not answering, without a microphone, stopping partway and normal; pages with links opened and closed for a minute while a test program read them the way a screen reader does (an older build ended, this version did not); every page in German and French on a screen of 360 points. On a Fairphone 6: the update from 1.0.35 with a PIN, a wrong and the right PIN, three fresh starts, a voice message made from a test tone, and two made-up films, one of each kind, with three jumps. Not tried: a real microphone, a real server, a real screen reader on the phone, and a reader whose very first question to the app is what's under the finger, on a link; that may still go wrong.

## v1.0.35 (2026-12-31)

**Fixed: films that got stuck on the Fairphone 6.** After a jump, the phone's video chip gets stuck with films of some sizes and formats, for example 640 x 352. The processor now reads those.

**New: Try again.** When a film stops by itself, the app says so, with a button that opens it again at the same place.

**Fixed: Settings.** The row "Chat bubbles" shows a new choice right away.

**Fixed: a rare crash.** ChatCtrl could, rarely, close by itself while a window to save a file closed.

Checked on a Fairphone 6 with a made-up server: sent films of 640 x 352 and 1280 x 720, their preview pictures, playing and jumps; the update from the last version with a PIN, a wrong and the right PIN. On a PC with the phone's system: the message that a film stopped, with Try again; settings to a file and back; the main pages in German and French on a screen of 360 points; the pages at rest. Not tried: a real Matrix server, and a film that gets stuck by itself.

## v1.0.34 (2026-12-30)

"Forgot PIN?" now erases only once your phone's keyring is open. The keyring can ask for its password first, and that question can stay up for two minutes; before, your sign-in and chats were already being erased while it waited (found by reading). Close the question, leave it unanswered or answer the phone's own question with no, and nothing is touched: the page says the lock is still on. With large text, the quick reactions go over two lines, so "More reactions" is in sight; the grey hint in an empty field shows whole; and a sheet's long title takes two lines. "Explore" says under the server field what it is for. Checked on a Fairphone 6 with made-up data, a stand-in for the server and a test build of the same code: updated from 1.0.33 with a PIN, a wrong PIN refused, the right one opens, five locked starts in a row, the reactions, the sheets and "Forgot PIN?" to its end. On a PC with the phone's system: the main pages in German at normal and large text, in English and German on its side, 400 starts, and every file compared before and after for each of those answers. Not tried: a real Matrix server and calls.

## v1.0.33 (2026-12-30)

**Fixed:** when your sign-in isn't in the phone's keyring any more, ChatCtrl says so, with a button that goes on at your own server. Before, it looked as if you had never signed in.

**Fixed:** while the phone asks for the keyring's password, ChatCtrl says after three seconds that your sign-in can't be read yet, and goes on by itself after the answer. The same for a PIN typed in the meantime.

Checked on a PC with the phone's system and a stand-in server: the sign-in taken out of the keyring, signed in again, restarted, signed out, restarted; "Forgot PIN?"; updated from 1.0.32 with the app lock on; the keyring's password asked and answered late, also with a PIN typed in the meantime, with both keyring services; 400 starts one after another, half of them with the app lock on and half on one processor core. On a Fairphone 6: updated from 1.0.32 with an app PIN, a wrong and the right PIN, five starts. Not tried: a real server, a real finger on the screen.

## v1.0.32 (2026-12-30)

**Better:** On the app lock's page a wrong PIN is now always told in sight, also with the phone on its side and the page scrolled down. During the wait after five wrong tries the page stays where you scrolled it, so "Forgot PIN?" can be reached. When "Forgot PIN?" isn't confirmed, the page says that nothing was deleted.

At large text a space with a long name no longer makes the row of filters wider than the screen, long titles go on in a second line, long words in the settings get smaller letters instead of breaking, and the tabs of "Media and files" show their whole names. A mistyped server address gets a sentence in your own language. In German your device is called "Telefon" everywhere.

JPEG XL pictures are no longer opened: a damaged one could keep the system's picture reader busy for ever.

Tested on a Fairphone 6: updating over 1.0.31 with an app PIN, unlocking by touch and with typed digits. The rest was seen in the same system on a PC, with a made-up server. Turning the phone itself and a finger on the screen were not tried.

## v1.0.31 (2026-12-29)

an open chat stays open when you turn the phone, with what you were typing, a reply or change you had started, your place in the chat, and an open thread or room info. Before, a chat you opened with the phone on its side was gone when you turned it upright: you saw the list of chats, and "Pick a chat" when you turned back.

**Changed:** on its side, with normal text size, a chat now always stands beside the list of chats. Before, it filled the whole width when you had opened it upright.

**Fixed:** a notification you tap while the settings are open on its side opens the chat in front of you. Before, it opened behind the settings.

**Fixed:** the page for your PIN with a real keyboard. When ChatCtrl started locked, or after a wrong PIN, what you typed often didn't arrive. Enter could type a digit instead of giving the PIN.

**Better:** "Forgot PIN?" erases nothing when ChatCtrl was opened, with a finger for example, while the phone was still asking for its password. When the password isn't confirmed, it now says that nothing was deleted.

Tried on a Fairphone 6: the update over 1.0.30 with the app lock on, a wrong and the right PIN, sending and receiving in a chat, room info, and the largest text. Turning was tried in the phone's system on a computer, not by turning the phone itself, and not during a call. The keyboard and "Forgot PIN?" were tried there too, the last with a made-up password prompt.

## v1.0.30 (2026-12-29)

when the server refuses a change to a message you sent, you now see "Not sent" and your words come back to the box, so you can try again. In 1.0.29 such a message looked as if it had been changed, while nobody else saw the change, and everything you wrote after it in that chat stayed on the phone without a word. The same goes for a reaction, a vote or a deletion that is refused: it says "Not sent", and the chat goes on.

**Good to know:** if messages are still waiting in such a chat, they are sent when you open that chat after this update. So something you wrote earlier can go out then.

**Fixed:** if you leave a chat while changing the words under a photo, video or file and finish it later, it stays a photo, video or file. If the app can't find out what the message was, it sends nothing and your words stay in the box.

**Fixed:** a change to a message that is far back in the chat is sent. Before, your words could be lost.

**Fixed:** with two fingers a picture you had already moved with one finger can be zoomed. Before, the second finger did nothing when it came later.

Checked on a PC with the phone's system, a made-up server and a stand-in for a finger: refused changes, reactions and deletions, also in a thread and while another page was open; changing the words under a photo and a video after coming back; a change made without a connection; an encrypted chat; and zooming a picture. On a Fairphone 6: updated over 1.0.29 with an app PIN, with a refused change and a waiting message left from 1.0.29. The message went out when the chat was opened, and the change came back to the box and could be sent. Also a chat with large text. Not tried: a refused vote, a real finger on the screen, turning the phone itself, and a real server.

## v1.0.29 (2026-12-29)

swiping a message to the right replies to it, by finger. Before, the page went back to your chats instead; it only worked with a mouse. It is now as on Android: the message goes along with your finger, a reply symbol appears beside it, and when you have gone far enough the symbol gets its colour, the phone buzzes once and letting go replies. Swiping from the left edge of the screen still goes back.

**Fixed:** the chat scrolls when your finger starts on a message with a link, and holding such a message opens its menu.

**Fixed:** with large text, swiping replies too, and the close and send buttons stay on the screen when you reply to somebody with a long name.

**Fixed:** a tap on somebody's picture in a long message no longer makes the chat jump.

**Fixed:** the map of a shared place follows your finger to the right too. Before, the page closed instead. Swiping from the left edge of the screen, or from below the map, still goes back.

**Fixed:** in "Send location" the pin stays where you put it when you move the map. Before, it jumped to where you let go, and that place would have been sent. A tap still puts the pin somewhere else.

Checked on a PC with the phone's system and a stand-in for a finger: replying by a swipe in two text sizes, messages with a link, moving, zooming and turning the map, and sending a location to a made-up server. On a Fairphone 6: updated over 1.0.28 with an app PIN, replying by a swipe with a stand-in for a mouse, and large text. Not tried: a real finger on the screen, turning the phone itself, and real map pictures.

## v1.0.28 (2026-12-29)

What you send comes into sight, also when you had scrolled up, and also replies, pictures, stickers, locations and messages of more than one line. Before, it often stayed below the edge.

**Fixed:** many messages at once no longer hold up the chats. In a test with a stand-in server, after 60 messages at once nothing new appeared in the chats for over 20 seconds; now later messages are there at once.

**Fixed:** no late notifications for messages you have already read. In the same kind of test they went on for about 30 seconds after the chat was opened.

**Fixed:** holding a chat or a message that is only half in sight at the edge of the list opens its menu. Before, the chat opened instead, or no menu came.

**Better:** when you turn the phone while typing, or the keyboard opens, the field you type in stays in sight and you go on typing in it, also in questions such as "Send location". In a long room topic the question follows the line you write. The menu for photos, files and stickers scrolls when it is higher than the window.

Checked on a Fairphone 6 with a stand-in server and a test build of the same code: update from 1.0.27 with a PIN, a wrong PIN refused, sending, receiving, replying with a swipe (with a mouse pointer; by finger the page went back instead, repaired in 1.0.29), a reply that stays while you may not write for a moment, large text. The rest was checked on a PC with the phone's system. Not tried: turning the phone itself, scrolling with a real finger, voice messages and a real server with this version.

## v1.0.27 (2026-12-28)

In 1.0.26 the on-screen keyboard could close by itself as it opened with the phone on its side: the message field lost its place for typing as soon as the window got that low. You can type at every height again, and a one-line message stays whole above the keyboard. (Found on a PC with the phone's system.)

**Fixed:** a long message you are writing keeps its right height after the phone was turned.

Turning the phone while you type can still take you out of the field, as before: one tap brings you back.

## v1.0.26 (2026-12-28)

The app PIN and the sign-in now survive a change of the phone's keyring service (from gnome-keyring to oo7). Before, a PIN changed after such a switch could end up in the keyring twice. Found by testing on a PC. Also closed: in rare cases a check at the start could keep the app from opening (seen in another Ctrl app, not in this one).

**Better:** with the phone on its side the chat list keeps its room, New chat stands beside the tab bar as an icon and no longer covers the last chat, and the message field stays above the keyboard. After turning the phone back at a large text size, the list takes the whole width again. Long buttons and lines are shown whole at a large text size.

Checked on a Fairphone 6: update from 1.0.25 with a PIN, PIN changed, old PIN refused, chat list and a chat upright. The pages on their side were checked on a PC with the phone's system.

## v1.0.25 (2026-12-27)

**Fixed: opening Settings could change your notifications.** "Group chats" and "Direct chats" could be set to "All messages" on your account just by opening the page. If you use another choice there, look whether it still stands. These rows now show what your server has right then, also when encrypted chats have another choice than other chats; when it can't be read they are off and say why, and a refused change is said and taken back. **Fixed: ignoring someone could empty the rest of that list, and adding a sticker the rest of your own pack.** ChatCtrl changed its own copy of the list and sent that to your server; when the copy wasn't there yet, right after signing in or when it couldn't be read, only the new entry was left. Now it reads the list from your server right before each change and changes only that one entry; when the server doesn't answer well, nothing is changed and ChatCtrl says why. Your list of direct chats is checked in the same way before you accept or decline an invitation to one or start one. The notifications, the ignored people and the stickers were seen on a PC with the published 1.0.24 and a made-up server; the direct chats were found by reading the code. Holding one of your own stickers to remove it no longer also sends it to the chat; this too was seen with 1.0.24. Messages about a refused action now show on the open sheet; before, they were hidden behind it. When declining an invitation from its page fails, ChatCtrl says so; before, the page just closed. A picture that didn't load is asked for again when it comes into view or the connection is back; before, only when you opened the chat again. These last three were found by reading the code. Tried on a PC with the phone's system and a made-up server, and the update on a Fairphone 6; not with a real Matrix server.

## v1.0.24 (2026-12-27)

Two things to know first. When ChatCtrl's settings file was damaged, "Verified devices only" went off without a word, and the keys of your messages also went to devices nobody had verified. Now it is on when it isn't known, and ChatCtrl says so. If ChatCtrl ever told you that something saved couldn't be read, look in Settings whether "Verified devices only" is as you want it. And after one message that couldn't be sent, everything you wrote after it in that chat kept waiting; now sending goes on by itself when the server is back, in the same order and each message once. A message the server refuses still holds up the ones after it, and ChatCtrl now says that. A message you just sent no longer hides behind the text field. A tap on the red sign sends again. Favourite and Low priority go back when the server refuses. The card above the chats stayed after you had verified the device or set up recovery; now it goes, and "Not now" holds until the next start. If you unlock with your finger, the app asks for your PIN once after this update; after that only the fingers enrolled at that moment open it, and a finger added later asks for the PIN first. If the app locks while you change your PIN or turn the lock off, that ends and nothing is changed behind it; when you leave Settings during the question for your finger, the reader is given back. At large text the chats page, menus, settings and invitations fit the screen. A picture that can't be shown says so; one with too many pixels, or a large animation, could take all of the phone's memory (found by reading; the new version was tried with such files on the PC). Of a very large animation the first picture is shown. Tried on a PC with the phone's system, with made-up accounts and a stand-in server and fingerprint reader, in English, Dutch, German and French; on a Fairphone 6 with the same stand-ins: the update from 1.0.23 with the PIN and then the finger, messages sent while the server gave no answer (also over a restart), a refused message and the red sign, damaged settings with "Verified devices only", the card above the chats, recovery set up and turned off, Favourite and Low priority refused, setting up the lock and changing the PIN while the phone locks, a picture that can't be shown, and large text in German and French; a real finger and real servers were not tried. Also not tried: sending after the phone itself lost its network, and while the connection rests because of push.

## v1.0.23 (2026-12-26)

**Fixed:** A phone sound service that doesn't answer no longer holds up ChatCtrl's window when you play a video or a voice message. A video or voice message that is still loading no longer starts by itself behind the app lock or another app: a video waits and starts once you unlock, a voice message waits for another tap. A voice message that can't be loaded or played now says so, but only while its chat is open. A video's button is called Play or Pause according to what it shows, also for a screen reader. The PIN keys stay where they are when a message appears above them.
These faults were found by reading the code. The repaired version was tried on a Fairphone 6 with a stand-in for the server: a slow video and a slow voice message while the app was covered, a broken voice message, the end of a video, a sound service that never answers, the PIN page, and the update from 1.0.22 with a PIN and with damaged files.
A voice message that is already playing goes on when you open another app; it stops when ChatCtrl locks. (The notes for 1.0.21 said it pauses behind another app. That is only so for videos.) Not tried: a real Matrix server, real calls and unlocking with a fingerprint.

## v1.0.22 (2026-12-25)

**Fixed:** incoming calls didn't ring: the phone's service for ringtones and vibration refused the request. Now it's asked the right way, and the ringing ends when you decline, when the caller hangs up and when it has rung out.
**Fixed:** right after signing in, ChatCtrl showed a notification for the last message of nearly every chat. What was there before you signed in no longer notifies, and no message notifies twice. Messages that came while ChatCtrl was closed still do, at the next start. (An account that signed in with an older version keeps notifying as it did; an invite in the first minute after signing in only shows in the list.)
**New:** a short vibration for PIN keys, switches, another tab and a long press, and a firmer one for a wrong PIN. It follows the phone's own feedback setting and makes no sound.
Seen on a Fairphone 6, with stand-ins for the server and for the ringing service: calls ringing, declining, the caller hanging up; signing in without old notifications, and one notification for each new message. Not tried: a real call, the real ringtone, answering, and the vibrations in this app (the same code was tried in ClockCtrl).

## v1.0.21 (2026-12-25)

A damaged settings or lock file no longer counts as empty: it is kept under another name, you are told once, and the app lock stays on. A sign-in that can't be read is kept too, with the messages it belongs to; sign in again to go on, and when you sign out ChatCtrl asks whether to delete it as well. The app lock can't be turned off while the phone's keyring doesn't answer. The app lock now covers open menus and dialogs too, videos and voice messages pause behind it and behind another app, and nothing counts as read there.

## v1.0.20 (2026-12-24)

With the app lock on "As soon as you leave", opening a menu or a list no longer locks ChatCtrl. Leaving the app still does. When a server can't be reached at sign-in, the message now says so. The ring with unread chats is lit right after signing in. "Decline" and "Accept" fit at large text.

## v1.0.19 (2026-12-24)

If the phone's keyring doesn't answer when ChatCtrl starts, it no longer shows the welcome page as if you were signed out: it says so and goes on by itself when the keyring answers. "Forgot PIN?" says exactly what is erased, message keys included, and that you need your recovery key for old messages; it asks twice, after your phone's password. After wrong PINs, a wait that is over no longer starts again when you open ChatCtrl again.

## v1.0.18 (2026-12-24)

**New:** a name change shows the old and the new name, and a new picture says so.
**New:** a message that can't be read says why: sent before you joined, key not shared by the sender, or an unverified device. For older messages you can enter your recovery key right there.
**Fixed:** panels that are filled after opening, such as Spaces, now show all their rows.

## v1.0.17 (2026-12-23)

"Forgot PIN?" now says what it erases, asks twice, and takes the app lock off only after your chats and keys are gone from this phone. If it is interrupted, ChatCtrl finishes it at the next start. It also works when your server can't be reached, and then says what may be left there. Some settings and messages no longer get cut off with large text.

## v1.0.16 (2026-12-22)

People joining or leaving a call no longer show up as changed room settings, and what went wrong with signing in, verifying a device or notifications is told in plain words in every language.

## v1.0.15 (2026-12-22)

ChatCtrl looks and works more like the Android app: Explore searches public rooms on any server and joins or opens them, pinned messages show at the top of a chat, pictures can be zoomed with two taps, and chats run behind the tab bar. Sheets no longer cut off their last lines, and tapping the small call picture opens the call instead of leaving the app full screen.

## v1.0.14 (2026-12-22)

**New:** Make a space and manage it (name, topic, picture, invites, its chats, leaving), and take a picture of a sign-in QR code with CameraCtrl when it is installed. Fixed: the Spaces sheets were cut off at the bottom of the screen, the first chat could sit half hidden under the filters, and a message's menu was wider than the screen.

## v1.0.13 (2026-12-22)

**New:** Calls in encrypted chats work. ChatCtrl now ships a call engine that encrypts and decrypts a call's sound and picture (WebKitGTK 2.55 with libwebrtc, built and attested by this repository), as the Android app's web view does: voice and video calls in direct chats and groups, in both directions. Checked on a test server against Element Call: the other side hears and sees the phone and the phone the other side, a group of three, ten minutes without a touch, and a network drop and return. A call is never started without that encryption. The call's sound goes through the phone's echo canceller.

## v1.0.12 (2026-12-22)

**New:** Calls have ChatCtrl's own screens: a ringing screen with Decline and Answer, a call screen with its own header and buttons (microphone, camera, audio output, hang up), a call bar when you leave the call screen, and an Ongoing call notification. Calls in chats without encryption now work in both directions (before, the others never heard or saw you and the call dropped after a few seconds). Calls in encrypted chats are not started yet: ChatCtrl explains why instead; they come with the next call engine, which is built and tested. Ringing stops when you answer elsewhere or the caller gives up, with a Missed call notification. A call shows as Call in the chat list. Files can be sent with Open with ChatCtrl. Tapping the open tab goes back to the top.

## v1.0.11 (2026-12-22)

**Changed:** The app lock is harder to get around: its PIN key is also bound to a value in the phone's keyring, deleting ChatCtrl's files no longer turns the lock off or resets the wait after wrong PINs, and ChatCtrl locks when the phone's screen locks or the phone goes to sleep. Your PIN stays the same. A homeserver over plain http is only accepted on your own network; one on the internet is refused with an explanation (an account already signed in is not touched). A copied recovery key leaves the clipboard after a minute. PINs of 10 to 12 digits fit the screen, and messages show above the tab bar instead of on it.

## v1.0.9 (2026-12-16)

Final review on a real phone: layout and text fixes (labels no longer cut off, in all four languages), lower idle CPU use where found, and screenshots for GNOME Software. Details in the commits.

## v1.0.8 (2026-12-15)

The floating tab bar sits lower: 12 px above the bottom edge instead of higher up, with lists, mini player, buttons and toasts moved along.

## v1.0.7 (2026-12-15)

Fixes from a security review and testing on a real phone: the app lock checks one PIN at a time (also for Enter on a keyboard), plus app-specific fixes listed in the commits.

## v1.0.6 (2026-12-15)

Works when installed from the Ctrl apk repository (in /usr) as well as with install.sh.

## v1.0.5 (2026-12-15)

Full review: memory leaks fixed, lower idle battery use, smoother scrolling with the Android blur, text grows with the system text size, no keyboard popping up on page open, a "Run in the background" switch where the app can run in the background, translations and dates in your language, and many smaller look and stability fixes.

## v1.0.4 (2026-12-14)

Can hand its notifications to NtfyCtrl, the shared ntfy service: one small background process for all Ctrl apps instead of each app staying resident. Notifications look exactly the same. Without NtfyCtrl the app works on its own as before.

## v1.0.3 (2026-12-14)

Every screen now lines up with 20 px on both sides like the Android app: no more empty strip on the right of the chat list, top bars no longer indented twice (the room name has room again), long incoming bubbles reach the right edge, and the onboarding welcome text no longer gets cut off.

## v1.0.2 (2026-12-14)

The Ctrl Tonal look of the Android app: colours from one tone (colour from the system accent by default), floating tab bar, unread ring, new chat top bar that fits phone screens, new cards, switches and top bars, the /shrug and /tableflip easter egg, new app icon, system fonts.

## v1.0.1 (2026-12-14)

Missing icons replaced with the phone's own; the app icon on the welcome screen no longer shows as a broken image.

## v1.0.0 (2026-12-13)

First release.
