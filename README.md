# PumpkinTAB

A tab list plugin for [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin): header and footer, name
formats, sorting, name tags, scoreboards, boss bars, an action bar and chat formats.

## Install

1. Put `pumpkin_tab.wasm` in the server's `plugins` folder and start the server.
2. Edit `plugins/data/PumpkinTAB/config.yml`.
3. Run `/tab reload`.

Two plugins are optional:

- [PumboPerms](https://github.com/PumboMC/PumboPerms) decides who is in which group and supplies
  prefixes, suffixes, rank, weight, groups and meta.
- [PumpkinPIE](https://github.com/Rennex07/PumpkinPIE) answers placeholders PumpkinTAB does not know.

## Text

Every text takes `&7` codes, `&#ff8800`, and tags: `<red>`, `<#ff8800>`, `<bold>`, `<italic>`,
`<underlined>`, `<strikethrough>`, `<obfuscated>`, `<reset>`, `<gradient:red:#ffaa00>`,
`<rainbow>`, `<click:open_url:"https://example.com">` and `<hover:show_text:"text">`.

Built-in placeholders:

| For | Placeholders |
|:--|:--|
| Player | `%player%` `%viewer%` `%group%` `%uuid%` `%player_ip%` `%bedrock%` `%permission_level%` |
| State | `%health%` `%max_health%` `%food%` `%gamemode%` `%ping%` `%pingcolor%` `%coloredping%` |
| Place | `%world%` `%dimension%` `%x%` `%y%` `%z%` `%worldonline%` |
| Server | `%online%` `%max_players%` `%server_name%` `%tps%` `%mspt%` `%uptime%` `%time%` `%date%` |
| PumboPerms | `%pumboperms_prefix%` `%pumboperms_suffix%` `%pumboperms_rank%` `%pumboperms_group%` `%pumboperms_weight%` `%pumboperms_groups%` `%pumboperms_meta:<key>%` |
| PumboPerms aliases | `%perm_prefix%` `%perm_suffix%` `%perm_rank%` `%perm_group%` `%perm_weight%` `%perm_groups%` `%perm_meta:<key>%` |
| Config | `%animation:name%` `%condition:name%` |

PumboPerms placeholders are answered while PumboPerms is loaded; without it they stay as written.
`%name|text%` shows `text` when `%name%` has no value. A placeholder nobody answers stays on
screen as written, unless it is listed in `tab-list.autohide`.

## Configuration

The shipped `config.yml` lists every setting. Everything after `scoreboard` is off, or changes
nothing, by default. A mistake in one of those sections turns off that section and is named in
the server log and by `/tab reload`.

### Groups and sorting

```yaml
groups: [owner, admin, vip, default]   # highest first
op-level-groups: {four: owner}
sorting-rules:                         # each rule breaks the ties of the ones above
  - 'GROUPS:owner,admin|vip,default'   # | puts groups on the same level
  - 'PLACEHOLDER_HIGH_TO_LOW:%health%'
  - 'PLACEHOLDER_A_TO_Z:%player%'
```

With PumboPerms, a player is in the first group in `groups:` that PumboPerms lists among their
inherited groups; `default` is skipped there so `op-level-groups` still applies. Without
PumboPerms, a player is in the first group whose node, `group.<name>`, they hold. Without
`sorting-rules` the list is in group order. The other rules are `PERMISSIONS:node,node`,
`PLACEHOLDER:%name%:value,value`, `PLACEHOLDER_Z_TO_A` and `PLACEHOLDER_LOW_TO_HIGH`.

### Header, footer and names

```yaml
header-footer:
  enabled: true
  header: ['<gradient:aqua:blue>My Server</gradient>']
  footer: ['&7%online% online']
  disabled-worlds: [arena]
tab-list:
  enabled: true
  format: '%perm_prefix%%player%'
```

### Designs

`header-footer`, `tab-list`, `scoreboard`, `bossbar`, `name-tags`, `action-bar` and `chat` take a
`designs` list. The first entry whose condition holds is used, and whatever it leaves out comes
from the section itself.

```yaml
scoreboard:
  enabled: true
  title: '&bMy Server'
  lines: ['&7Health: &f%health%', '', '&7Ping:||%ping%']   # text||right side||score
  designs:
    - name: staff
      condition: 'group:owner,admin'
      title: '&cStaff'
      lines: ['&7TPS: &f%tps%']
```

A condition is `world:lobby,arena*`, `group:vip`, `permission:my.node`, a comparison such as
`%health%<5`, or the name of an entry in `conditions`. `!world:`, `!group:`, `!permission:` and
`!name` turn it around. Separate several with `;` or write a list, and all of them have to hold.

### Conditions and animations

```yaml
conditions:
  low-health:
    conditions: ['%health%<=6']
    type: AND            # or OR
    true: '&c%health%'
    false: '&a%health%'
animations:
  title:
    change-interval: 1000   # milliseconds
    texts: ['&bMy Server', '&3My Server']
conditions-use-pie: false    # true lets every condition read PumpkinPIE placeholders
```

Comparisons are `=` `!=` `<` `<=` `>` `>=`, `<-` contains, `|-` starts with and `-|` ends with. `!`
in front of the last three turns them around.

### Boss bar

```yaml
bossbar:
  enabled: true
  title: '&b%player%'
  color: 'BLUE'
  per-player: true                      # one bar each, so the text can be about the player
  progress: '%health%/%max_health%'     # or a percentage
```

### Name tags

```yaml
name-tags:
  enabled: true
  prefix: '%perm_prefix%'
  suffix: ''
  color: 'red'                # empty takes the colour the prefix ends in
  visibility: 'always'        # never, hide-for-other-teams, hide-for-own-team
  collision: 'always'         # never, push-other-teams, push-own-team
  override-teams: false       # false leaves players in a /team team alone
```

### Numbers on names

```yaml
belowname:
  enabled: true
  title: '&cHP'
  value: '%health%'
playerlist-objective:
  enabled: true
  value: '%health%'
  render-type: 'hearts'       # or integer
```

`display` shows text instead of the number.

### Action bar

```yaml
action-bar:
  enabled: true
  interval-ticks: 20          # at most 30
  text: '&7%x% %y% %z%'
```

### Chat

```yaml
chat:
  enabled: true
  format: '%perm_prefix%%player%&7: &f%message%'
  name-hover: ['&7World: &f%world%']
  name-click: 'suggest_command:/msg %player% '   # run_command, open_url, copy_to_clipboard
  per-world: false
  nobody-heard: '&7Nobody heard you.'
  local:
    radius: 100               # blocks, 0 is off
    global-prefix: '!'
    local-tag: '&7[L] '       # shown by %scope%
    global-tag: '&6[G] '
  links: {enabled: true, format: '<underlined>%link%'}
  mentions:
    enabled: true
    format: '<yellow>%mention%'
    sound: 'minecraft:entity.experience_orb.pickup'
  designs:
    - condition: 'group:admin'
      format: '&c%player%&7: &e%message%'
join-quit:                    # also works with chat off, '' keeps the server's message
  join: '&a+ %player%'
  quit: '&c- %player%'
```

What a player writes is shown as text. The `chat.*` permissions below let them use colours and
styles; clicks, hovers and placeholders in a message never work. Click and hover tags work in the
format itself, not in the value of a placeholder. A message that another plugin cancelled is not
sent, and players who hide chat in their client settings do not get it.

### Values

```yaml
placeholder-replacements:
  gamemode: {creative: '&bC', else: ''}
  ping: {0-80: '&a%value%', else: '&c%value%'}
ping-colors:
  up-to: {80: '&a', 160: '&e', 300: '&6'}
  above: '&c'
time:
  offset: '+07:00'
  time-format: 'HH:mm'
  date-format: 'yyyy-MM-dd'
```

## Commands

| Command | Permission |
|:--|:--|
| `/tab scoreboard\|bossbar\|actionbar [on\|off\|toggle]` | `PumpkinTAB:toggle` |
| `/tab scoreboard\|bossbar\|actionbar on\|off\|toggle <player>` | `PumpkinTAB:use` |
| `/tab scoreboard show <name>` | `PumpkinTAB:scoreboard.show` |
| `/tab reload` | `PumpkinTAB:use` |
| `/tab info` | `PumpkinTAB:use` |
| `/tab check <player>`, `/tab debug <player>` | `PumpkinTAB:use` |
| `/tab parse <player> <text>` | `PumpkinTAB:use` |
| `/tab chat <player> <message>` | `PumpkinTAB:use` |
| `/tab preview <text>` | `PumpkinTAB:use` |
| `/tab groups`, `/tab placeholders` | `PumpkinTAB:use` |

| Permission | Default | Allows |
|:--|:--|:--|
| `PumpkinTAB:command` | everyone | Reaching `/tab` |
| `PumpkinTAB:toggle` | everyone | Hiding and showing one's own displays, kept across restarts |
| `PumpkinTAB:use` | operators | The staff commands |
| `PumpkinTAB:scoreboard.show` | operators | Picking a scoreboard by name |
| `PumpkinTAB:chat.color` | operators | The sixteen colours in chat messages |
| `PumpkinTAB:chat.format` | operators | Bold, italic and other styles in chat messages |
| `PumpkinTAB:chat.hex` | operators | Hex colours, gradients and rainbows in chat messages |

## Limits

- A name in the tab list looks the same to everybody. The server has no per-viewer names.
- Bedrock clients get the sidebar, boss bars, the action bar and chat. The header, footer, names and
  order in the list, name tags and the numbers on names are Java only. Java players do see Bedrock
  players' formatted names, and `%ping%` has no value for a Bedrock player.
- The name in a name tag takes one of the sixteen named colours. Prefixes and suffixes take any.
- While a scoreboard, name tags or a number on names is on, players see a scoreboard of their own.
  Teams made with `/team` are copied to it, objectives made with `/scoreboard` are not.
- The server gives plugins no time zone, so `time.offset` has to be changed by hand for daylight
  saving time.
- Formatted chat is sent as system messages, so it is not signed and cannot be reported.
- The server runs chat handlers in the order they were registered. PumpkinTAB registers after the
  plugins that load at startup. Run `/tab reload` after loading another chat plugin at runtime.

## Build

```sh
cargo build --release --target wasm32-wasip3
```

The plugin is built against Pumpkin `0.3.0+26.4-26.70`, commit
`6f6321a824462476d958f854b29c11bf005e6993`.

## License

GPL-3.0-only.
