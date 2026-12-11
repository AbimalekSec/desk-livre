# Mechanics sheet

Target: `C:\Users\xryuk\Downloads\AnyDesk.exe`
(AnyDesk 9.8.4.0, Windows, x86 PE32, sha256
`3f5a98b1a162ae3b3adf07df38cd554943e79919ff4ae90b44f392959887da22`).

This sheet now records what was **actually read out of the original**, with
addresses. Two address spaces are used:

- **Outer loader** addresses (`0x40xxxx`) are in the file that was opened as the
  target.
- **Inner program** addresses (`0x10xxxxxx`) are in the real AnyDesk PE that the
  loader unpacks in memory (image base `0x10000000`). They are reached after the
  unpacking described below.

# How the original was unpacked

## 1. The loader decrypts the whole `.data` section

`FUN_004033f4` (`0x4033f4`) is a byte generator over the `.data` section. Its
disassembly is the proof (the loop count is `0x81b4cc`, not `0x1124`):

```
0x4033f5  mov edx, 0x219a000      ; start = .data virtual address
0x4033fa  mov ecx, 0x1124        ; state = seed
0x4033ff  mov esi, 0x81b4cc      ; 8,500,428 bytes
0x403404  imul ecx, 0x19660d
0x40340a  add  ecx, 0x3c6ef35f
0x403410  mov eax, ecx
0x403412  shr eax, 0xc
0x403415  xor [edx], al
0x403417  inc edx
0x403418  sub esi, 1
0x40341b  jne 0x403404
```

So the formula is a Numerical-Recipes linear congruential generator:

```
state = 0x1124
for each byte:
    state = state * 0x19660d + 0x3c6ef35f   (mod 2^32)
    byte  = byte XOR (state >> 12)
```

The same generator is used by `FUN_004037e9` (`0x4037e9`) and `FUN_00403835`
(`0x403835`) for individual loader strings, e.g. `FUN_004037e9(0x3567ed37,
0x2199000, 14)` decrypts to `ldr_thunk_data`.

## 2. What comes out is a raw LZMA1 stream

After the LCG step, the first five bytes at `0x219a000` are

```
5d 00 00 00 04
```

`FUN_004032f1` (`0x4032f1`, called from `FUN_00403225`/`FUN_004028d3` from
`FUN_004036a5` at `0x4036a5`) parses exactly this header:

- `*param_1 = bVar1 % 9` → `lc = 3`
- `param_1[1] = (bVar1 / 9) % 5` → `lp = 0`
- `param_1[2] = (bVar1 / 9) / 5` → `pb = 2`
- `param_1[3] = u32 at +1` → dictionary `0x04000000` (64 MiB)

`FUN_004036a5` then calls `FUN_00401947` (`0x401947`) with the input starting at
`0x219a005` and length `0x81b4c7` (= `0x81b4cc - 5`), and the range decoder
`FUN_00401b37` (`0x401b37`) expands it. This is standard LZMA1; the model tables
are set up by `FUN_00402c9c` (`0x402c9c`).

Reproduced with a normal LZMA decoder (Python `lzma`, `FORMAT_RAW`,
`FILTER_LZMA1`, `lc=3 lp=0 pb=2 dict_size=64 MiB`), it produces
**0x1d75000 bytes**.

## 3. The result is the real AnyDesk program

The unpacked bytes are a complete PE32 file image:

- image base `0x10000000`, entry `0x106124ef`, `SizeOfImage 0x1d81000`
- sections: `.text` (vaddr `0x10001000`, 0x10d5b8c bytes of code), `.rdata`
  (`0x110d7000`, 0xace2d8), `.data` (`0x11ba6000`), `.rodata` (`0x11c9d000`),
  `.reloc` (`0x11c9e000`)
- imports include `USER32`, `GDI32`, `WS2_32`, `WINHTTP`, `ADVAPI32`,
  `CRYPT32`, `IPHLPAPI`, `ole32`, `gdiplus`

The outer loader is only 55 functions; this inner image is the actual
application (tens of thousands of functions). All addresses below starting
`0x10` are in this inner image.

## 4. Loader facts (outer image)

| Address | What it does |
|---|---|
| `0x40335f` | `entry`. Calls `0x401620`, `0x401900`, `0x401409`, `0x4015cc`, then `0x4035b3` and jumps through a returned pointer. Returns 1000 / 1001 on failure. |
| `0x4035b3` | Main loader routine. |
| `0x4035fb` | Walks the PE sections, matches `.text` and `.itext`, copies `.text`'s raw size into the `.itext` header. |
| `0x4036a5` | Calls `FUN_004033f4`, sets up the decoder, calls `FUN_00403225` then `FUN_00401947`. |
| `0x40341f` | Builds the loader identity record (`release/win_9.8.4` at `0x2199248`, `9b184e732b98147292bb59540ce0260288f718ae`, `a64be3fc79539adc18215c58efabd22e`, `0x68740c9d`, `0x126d`) and calls `0x401000`, `0x40129b`, `0x401153`, `0x401395`. |
| `0x401000` | In-memory PE parser (`MZ`, `PE`, maps sections). Called with the range `0x404000`–`0x1d95000`. |
| `0x401153` | Resolves the API thunk table (`ldr_thunk_data`, `loader_entry_thread_thunk`). |
| `0x401b37` | LZMA range decoder (1,103 instructions, 159 blocks). |
| `0x402c9c` | Fills the LZMA probability/model tables. |

The embedded PDB path is
`C:\Gitlab-Runner\builds\T4hxUfUPM\0\anydesk\anydesk\release\app-32\win_loader\Static\AnyDesk.pdb`
(string at outer `0x219930c`).

# Real values and rules in the inner program

These come from the default configuration text embedded in `.rdata` of the
inner image (string at inner `0x113994d8`, read by `sub_10b52440` at
`0x10b52449`; a second block at `0x113389e0`), plus the named key strings that
the code references.

## Function-level readings (round 4)

These were read with `native_function_pseudocode` in the unpacked inner image
(image base `0x10000000`). Each row is what the function itself does, not an
inference from a key name.

| Function | Address | What the code does | Rule or value |
|---|---|---|---|
| `sub_10b52440` | `0x10b52440` | builds a `0x4019`-byte (16,409) text pointer at `0x1139c577` and hands it to the config parser | the built-in defaults are one `key=value` text block |
| `FUN_10646a70` | `0x10646a70` | registers the key `ad.image.target_fps` (string `0x119a2230`) at `0x10646c26` during app construction | target FPS is a config key read at startup |
| `sub_10490290` | `0x10490290` | reads `ad.security.auto_disconnect.timeout` (`0x119a9934`) at `0x1091ff63` while building the session object | idle timeout is a session setting, not a hard-coded timer |
| `sub_109629e0` | `0x109629e0` | reads `ad.session.sync_clipbrd` (`0x119f86ec`) and `ad.session.sync_clipbrd_files` (`0x119f86cc`) | clipboard text and clipboard files are two independent switches |
| `FUN_1096e440` | `0x1096e440` | reads `ad.image.quality_adaptive` (`0x119f87e0`) and `ad.session.quality_adaptive` (`0x119f87fc`) and returns their AND | adaptive quality requires **both** switches |
| `FUN_109da850` | `0x109da850` | formats `quality(subsampling=%s, ybits=%u, cbits=%u)`; descriptor `0` -> string `0x119fde54`, descriptor `1` -> `0x119fde84`; luma bits at `+5`, chroma bits at `+6` | `0` = `4:2:0`, `1` = `4:4:4` |
| `FUN_106888f0` | `0x106888f0` | calls `func_0x111fece4(8, ...)` and then uses `ad.anynet.token_salt` | the AnyNet auth salt is **8 bytes** |
| `sub_10849c30` | `0x10849c30` | formats `0x119e1178`: `Bandwidth: %.2f KB/s / chunk_size: %i / sndbuf_size: %i / send_upper: %i / send_lower: %i` into a window label | transfer chunk and socket sizes exist at runtime but are computed, not stored as literals |
| `sub_10440c80` | `0x10440c80` | registers the settings editors for `ad.image.quality_preset` (`0x119e6110`) and the neighbouring quality keys | the quality keys are edited through this panel |

Reading `FUN_10646a70` and `sub_10490290` in full also showed they are large
object constructors: the numeric literal is not in the function body, the value
comes from the parsed config block. That is why the values above are quoted
from the config text and the functions are cited as the readers.

## Function-level readings (round 5)

Read again with `native_function_pseudocode` on the inner image
(`itext.bin`, sha256 `4eb4c567…`). Same rule: each row is what the function
body does.

| Function | Address | What the code does | Rule or value |
|---|---|---|---|
| `FUN_1096e210` | `0x1096e210` | setter for `ad.session.quality_lossless` (`0x119f8824`): stores the flag at `+0xdf59`/`+0xdf5a`, updates the session object and notifies the setting | lossless quality is a per-session switch |
| `FUN_109da850` | `0x109da850` | formats `quality(subsampling=%s, ybits=%u, cbits=%u)`: descriptor `*param_1` 0 -> `0x119fde54`, 1 -> `0x119fde84`, anything else -> `0x119fdc14`; ybits at `+5`, cbits at `+6` | descriptor layout: subsampling u32 at `+0`, ybits u8 at `+5`, cbits u8 at `+6` |
| `FUN_109da8d0` | `0x109da8d0` | compares two quality descriptors | equal only when `+0`, `+5` and `+6` all match |
| `FUN_1054d730` | `0x1054d730` | validates a quality descriptor and dispatches to the encoder path; checks the session fields at `+4` and `+0xc`, then the descriptor through `0x109da83e`, `0x109da850` and `0x109da862` | the fast encoder path needs a valid descriptor |
| `FUN_1096e560` | `0x1096e560` | writes the session quality preset to `+0xdf54` and updates `ad.session.quality_preset` (`0x119f87b4`) | quality preset is per session |
| `FUN_1096e300` | `0x1096e300` | reads `ad.features.quality_adaptive` (`0x119f533c`); returns 1 only if the feature is on **and** session flag `+0x140 & 0x20` is set | feature flag AND session support |
| `FUN_10849c30` | `0x10849c30` | formats `0x119e1178` with `SetWindowTextW` | label shows `Bandwidth: %.2f KB/s`, `chunk_size`, `sndbuf_size`, `send_upper`, `send_lower` (computed at run time, not literals) |
| `FUN_1096ade0` | `0x1096ade0` | clipboard update: reads `ad.session.sync_clipbrd` (`0x119f86ec`) then `ad.session.sync_clipbrd_files` (`0x119f86cc`); sets bit `2` for text and bit `4` for files in the flags at `+0xe000`/`+0xe004` | text and file clipboard are independent switches |
| `FUN_1096de30` | `0x1096de30` | builds a clipboard message: updates the same flags, reads `ad.session.sync_clipbrd` (`0x119f86ec`), passes a `0x700`-byte buffer and a size field of `3` or `0x16` (22) depending on a session flag | clipboard message buffer is `0x700` bytes |
| `FUN_10a32da0` | `0x10a32da0` | discovery setup: reads `ad.discovery.enabled` (`0x119a98c0`) and registers the discovery callbacks on the six socket keys | discovery master switch |
| `FUN_10785960` | `0x10785960` | constructs the discovery object, reads `ad.discovery.enabled` (`0x119a98c0`), registers the socket callbacks and reads the port/range fields | discovery object wiring |
| `FUN_106888f0` | `0x106888f0` | on the AnyNet object at `+0x3880`: reads `ad.anynet.token_salt` and calls `func_0x111fece4(8, ...)` | token salt is 8 bytes |
| `FUN_109f6730` | `0x109f6730` | maps a `(feature value, bit)` pair to a config-key string, e.g. `param_2 == 0x20` -> `0x11a00cec` (`quality_adaptive`) | feature-bit lookup table |

## Connection and discovery

| Value | Original | Where | Read by |
|---|---|---|---|
| discovery multicast group | `239.255.102.18` | `ad.discovery.multicast_ip`, key at `0x11a02b30` | config table |
| discovery port | `50001` | `ad.discovery.multicast_port`, key at `0x11a02b4c` | config table |
| beacon repeat | every `1000` ms | `ad.discovery.repeat_interval`, key at `0x11a02aa4` | config table |
| beacons per round | `10` | `ad.discovery.repeat_limit`, key at `0x11a02af4` | config table |
| peer buffer | `5000` ms | `ad.discovery.buffer_interval`, key at `0x11a02b10` | config table |
| port range | `3` | `ad.discovery.port_range`, key at `0x11a02ac4` | config table |
| discovery encrypted | `1` (on) | `ad.discovery.encrypted=1` | config table |
| discovery enabled | `true` | `ad.discovery.enabled`, key at `0x119a98c0` | `FUN_10785960` (`0x10785960`, ref at `0x107859bd`), `FUN_10a32da0` (`0x10a32da0`, ref at `0x10a32de7`), `FUN_10604f10` (ref at `0x10c099fa`) |
| AnyNet listen port | `0` (OS-assigned) | `ad.anynet.listen_port`, key at `0x119c3f7c`; also in block `0x1196bdb8` | config table |

## Display and quality

| Value | Original | Where | Read by |
|---|---|---|---|
| target FPS | `60` | `ad.image.target_fps=60` | `FUN_10646a70` (`0x10646a70`, ref at `0x10646c26`) |
| quality preset default | `0` | `ad.image.quality_preset=0`, key at `0x119e6110` | `sub_10440c80` (ref at `0x10880ff7`) |
| session quality preset | (set per session) | `ad.session.quality_preset`, key at `0x119f87b4` | `FUN_1096e560` (`0x1096e560`) |
| adaptive quality | `true` | `ad.image.quality_adaptive=true` | config table |
| lossless quality | `false` | `ad.image.quality_lossless=false` | config table |
| monitor-switch timeouts | `750` / `5000` / `3000` ms | `ad.session.timeout.monitor_switch[.after_mouse/.after_focus]` | config table |

## Clipboard, files and bandwidth

| Value | Original | Where | Read by |
|---|---|---|---|
| clipboard sync default | `true` | `ad.session.sync_clipbrd=true`, key at `0x119f86ec` | `FUN_109629e0` (`0x109629e0`, ref at `0x10962a0c`), `FUN_1096ade0`, `FUN_1096de30` |
| clipboard files sync | `true` | `ad.session.sync_clipbrd_files=true`, key at `0x119f86cc` | `sub_104b1a60` (ref at `0x10962a7e`) |
| file-manager permission | `true` | `ad.security.file_manager=true` | config table |
| bandwidth limit | off, `0` KB/s | `ad.bandwidth.limit=false`, `ad.bandwidth.limit_kbs=0` | config table |
| session limits | none, `0`/`0` | `ad.session.limit_incoming=0`, `ad.session.limit_outgoing=0` | config table |

The clipboard settings UI is built by `FUN_107f3b00` (`0x107f3b00`), which
registers the checkboxes `cbox_synchronize_clipboards` (string `0x119d63a4`)
and `cbox_synchronize_clipboards_to_transfer_file` (`0x119d6374`).

## Session time, license and updates

| Value | Original | Where |
|---|---|---|
| session timeout | `0` (no limit) | `ad.license.info.session_timeout=0` in license block `0x113389e0` |
| session timeout countdown | `0` | `ad.license.info.session_timeout_countdown=0` |
| auto-disconnect timer | `0` | `ad.license.info.auto_disconnect_timer=0` |
| idle auto-disconnect | `600` s | `ad.security.auto_disconnect.timeout=600`, key at `0x119a9934` (ref at `0x1091fdde` inside `sub_10490290`) |
| trial length | `14` days | `ad.license.register.trial_duration=14` |
| update check | every `32400` s | `ad.security.update_check_interval=32400` |
| update activity | `600` s / recheck `1200` s | `ad.security.update_activity_interval`, `..._recheck_interval` |

So this build's license block says **no session time limit** (`session_timeout=0`),
which matches the person's request; the `600` s idle auto-disconnect is a
separate inactivity rule. The trial is only for registration.

## More defaults from the config blocks (round 5)

Both blocks were read in full (raw bytes at inner `0x113994d8` and
`0x113389e0`, not just the tool's 4 KiB preview):

| Value | Original | Where |
|---|---|---|
| address-book items per page | `10` | `ad.abook.items_per_page`, key at `0x119b149c` |
| keep accept window after close | `0` | `ad.session.keep_accept_after_close`, key at `0x119a88a4`; `sub_106861c0` reads it at `0x10686458` |
| chat feature | `true` | `ad.features.session.chat`, key at `0x119a85bc` |
| file-manager feature | `true` | `ad.features.file_manager`, key at `0x119a4de8` |
| screen-recording feature | `true` | `ad.features.screen_recording`, key at `0x119a3274` |
| image view / capture / render mode | `1` / `1` / `2` | `ad.image.viewmode`, `capturemode`, `rendermode` |
| image encoding mode / pixel format | `0` / `0` | `ad.image.encoding_mode`, `pixel_fmt` |
| fullscreen mode | `2` | `ad.image.fullscreen_mode` |
| auto-disconnect mode | `0` | `ad.security.auto_disconnect.mode=0` (the `600` s timeout is separate) |
| interactive access | `1` | `ad.security.interactive_access=1` |
| frontend clipboard | `1` | `ad.security.frontend_clipboard=1`, `frontend_clipboard_files=1` |
| main-password permissions | view_screen, control_input, sync_clipbrd, clipboard.files, file_manager, record_session all `true` | `ad.security.*` |
| TCP-tunnel rules | `10` forward / `10` reverse | `ad.license.info.tcp_tun.rules_limit=10`, `reverse_rules_limit=10` |
| address-book entry limits | `0` (unlimited) | `ad.license.feature.address_book.personal.entry_limit=0`, `company.entry_limit=0` |
| update check / activity / recheck | `32400` s / `600` s / `1200` s | `ad.security.update_check_interval`, `update_activity_interval`, `update_activity_recheck_interval` |

## Password and permissions

- Permission profiles live in `0x113389e0`: `_default`, `_full_access`,
  `_screen_sharing`, `_unattended_access`, each with `permissions.*` (audio,
  input, clipboard, file_manager, record_session, …) and a `pwd`/`salt` pair.
- `ad.security.two_factor_auth_flags=1`, `ad.security.frontend_clipboard=1`,
  `ad.security.frontend_clipboard_files=1`.
- AnyNet authentication uses `ad.anynet.token_salt`, `auth_tokens` and
  `accept_volatile_tokens` (see block `0x111d4a38`).
- `FUN_106a7380` (`0x106a7380`) builds the password panel (it references the
  `password` string at `0x119ab0e4`).

# What Desk Livre uses from this

Adopted in `app/src/mechanics.rs` and the running app:

| Mechanic | Value used | Source |
|---|---|---|
| capture FPS | **60** | `ad.image.target_fps=60` |
| discovery group / port | **239.255.102.18 : 50001** | `ad.discovery.multicast_*` |
| beacon interval | **1000 ms** | `ad.discovery.repeat_interval` |
| peer retention | **5000 ms** | `ad.discovery.buffer_interval` |
| discovery port range | **3** ports | `ad.discovery.port_range` |
| clipboard sync default | **on** | `ad.session.sync_clipbrd=true` |
| quality preset default | **0** | `ad.image.quality_preset=0` |
| session time limit | **none** | the person's request and `session_timeout=0` |
| password salt length | **8 bytes** | `FUN_106888f0` @ `0x106888f0` (`func_0x111fece4(8, ...)`) |
| adaptive quality gate | **image AND session switch** | `FUN_1096e440` @ `0x1096e440`, `FUN_1096e300` @ `0x1096e300` |
| colour subsampling | **4:2:0** on low, **4:4:4** on medium/high | `FUN_109da850` @ `0x109da850` (descriptor `+0`; ybits `+5`, cbits `+6`) |
| address-book page size | **10 entries** | `ad.abook.items_per_page=10` |
| accept window after close | **not kept** | `ad.session.keep_accept_after_close=0` (`sub_106861c0` @ `0x106861c0`) |
| session feature tabs | **chat, files, recording on** | `ad.features.session.chat`, `ad.features.file_manager`, `ad.features.screen_recording` |
| monitor switch delay | **750 ms** before a monitor change applies | `ad.session.timeout.monitor_switch=750` |

Deliberately kept as our own design (recorded in `mechanics.json` as
estimated):

- **Listen port 7070**: the original uses an OS-assigned AnyNet port
  (`listen_port=0`); a fixed port is needed so another computer can connect to
  a known address.
- **JPEG quality levels (45/65/80) and max frame widths (1280/1920/2560)**: the
  original's encoder is adaptive and its per-preset numbers were not recovered.
- **Adaptive quality thresholds (260,000 bytes down / 90,000 bytes up)**: the
  original's adaptation formula was not recovered; only the AND gate is real.
- **64 KiB file chunks, SHA-256 challenge-response passwords, 45 s accept
  timeout, one concurrent session, 9-digit desk id**: our own protocol values.

Not adopted:

- The original's **600 s idle auto-disconnect** and **14-day trial**: the person
  asked for a completely free app with no time limit.
- AnyDesk's relay network: Desk Livre connects directly between copies.

# Feature set confirmed in the inner image

The localized UI string tables of the unpacked inner image (sha256
`4eb4c5672730cbf9ef4b957b8ec3bb8193d9631918255cd4da3a8d93a5621144`)
name the features the original exposes: Address Book with tags, favorites and
invitations (`0x113ab0c8`), File Transfer with its settings entry (`0x113101e0`),
TCP Tunneling (`0x119fdbe0`), VPN (icons at `0x1118b7c0`), Wake-On-LAN
(`0x112e72b0`), Privacy Mode (`0x11c2fd84`), Remote Shell
(`ad.abook.item.menu.remote_shell`), session playback
(`ad.abook.item.menu.playback`), printer redirection (`ad.printer.installed`),
clipboard sync, audio, permission profiles, two-factor auth and unattended
access.

Desk Livre rebuilds the core remote-desktop ones and leaves the specialized
ones (TCP tunnel, VPN, Wake-on-LAN, remote shell, whiteboard, printer, audio)
out of this version.

# Features modelled

- "Este computador" address, desk ID, unattended password, accept-connections switch.
- Connect to another computer by address, with recent list and favorites.
- Incoming connection request with accept/refuse (auto-accepted when the unattended password matches).
- Remote screen view, mouse and keyboard control, fullscreen.
- Pause remote control on either side ("Controle ativo" / "Só visualizando").
- Choose which monitor is shared.
- Record the received session as a JPEG frame sequence.
- File transfer both ways, shared clipboard, text chat, session info.
- Local network discovery of other running copies.
- No clock, no session cap, no subscription.

# Limits recorded

- No global relay network: connect by IP address (same network, or internet
  with a forwarded port) or through local discovery.
- Audio, printer redirection and simultaneous multi-monitor view are not in
  this version; one monitor is shared at a time.
- Session recording is offered on the side that views the screen, and saves
  frames (not a video file).
- The original's real protocol internals (wire format, codec parameters, port
  numbers for relays) were not reconstructed; the values we took are the ones
  listed above with addresses.
- Remote control can only be verified with two computers; the build here was
  verified for compiling, for the unit tests, and for the saved screenshot.
