# Emoji and packs

termchat emoji are small pixel sprites written as text. They are not Unicode emoji and not image files. A sprite is a rectangular grid of at most 16×16 cells:

- `.` is transparent;
- `1` is the theme's text colour;
- `2` is the theme's accent colour;
- `3` is the theme's yellow;
- `4` is the theme's red.

The same sprite follows the theme on desktop and Android, nearest-neighbour, without smoothing. The terminal client does not draw pixels: it shows the exact reference such as `:smile:` or `:garden/leaf:`.

## References

A built-in sprite is written as `:name:`. A sprite from an installed pack is written as `:pack/name:`. Names use one to 32 lowercase ASCII letters, digits or underscores. Markdown code, code blocks, link labels and link addresses never turn references into sprites. An unknown reference stays exactly as text; nothing is downloaded or installed automatically.

If a message mentions a sprite from a pack you do not have, choose **Ask for pack** in the message menu. The request is an ordinary end-to-end encrypted text message, not a protocol feature. In a group it goes to the message's author in your direct chat, and only when they are your contact.

## Pack file format

A pack is a UTF-8 text file ending in `.emoji.txt`, at most 65,536 bytes, with a final newline. LF and CRLF both work; the canonical file uses LF. It holds one to 100 sprites. Example:

```text
termchat-emoji-pack 1
name: garden
author: a friend
version: 1

[berry]
..2..
.222.
23332
.222.
..2..

[leaf]
....2
..22.
.2.2.
2..2.
.22..
```

The header is exactly these four lines, in this order, with one space after each colon. The pack name is `[a-z0-9_]`, 1–32 characters. The author is a free public label of 1–120 UTF-8 bytes, not a personal-data field: put a nickname or project name there, not a real name, address, phone number or email. The version is 1–999999 without leading zeroes.

After the header comes one blank line, then the sprites. Each sprite is a `[name]` line and its rows, and one blank line separates sprites. Rows are rectangular, at most 16×16, use only `.1234`, and at least one cell is not `.`. Sprite names are unique inside a pack. Comments, extra fields, blank rows inside a sprite and blank lines at the end are rejected.

Check a file without installing or writing anything:

```sh
termchat pack check garden.emoji.txt
```

A valid file prints its metadata, canonical size and short hash. An invalid file prints the first precise reason and exits nonzero.

## Installing, sharing and deleting

Packs travel only as ordinary end-to-end encrypted documents. There is no catalogue, no public pack server, no URL download and no automatic installation.

To install one, press **Add pack** under a received `.emoji.txt` document, or open emoji settings, choose **Add pack** and select the file. Installing the same canonical pack again changes nothing. A different pack with the same name installs beside it; references are resolved by the pack's hash, and ambiguous choices are marked in the picker.

**Forward** sends the canonical pack file into the current chat or group. **Save** writes the canonical file where you choose. **Delete** removes only the local copy. After deletion, old messages show textual references again.

A pack is checked when it is installed, before forwarding or saving, and whenever encrypted state is loaded. An invalid stored pack is kept for inspection and counts toward the storage limits, but it is not drawn, forwarded or saved; the notice offers Delete.

At most 16 packs and 256 KiB of canonical pack data are stored. One message draws at most 64 sprites, and one source line at most 8.

## Style and copyright

The built-in set is original artwork drawn for termchat. Do not copy proprietary emoji sets, game sprites or other copyrighted artwork into packs. The built-in sprites follow the reactions: 1-pixel outlines on an 11×11 grid, open inside, one main colour and at most one accent. Small sprites read best with a clear silhouette and few details.
