# 2.2.0

- Reduced placeholder resolution work by skipping lines with no placeholders and caching repeated values within a refresh
- Added short-term caching and unreachable backoff for PumboPerms lookups
- Skipped action bar lookups for worlds and players where action bars are off or empty
- Cached Bedrock scoreboard lines per player so unchanged refreshes do not resend updates
- Reused computed name tags across worlds and avoided unnecessary coordinate and message rebuilds in chat
- Reduced file lock hold time and extra refreshes when players toggle their own display settings

# 2.1.1

- Groups and rank text now come from PumboPerms
- Added `%pumboperms_prefix%`, `%pumboperms_suffix%`, `%pumboperms_rank%`, `%pumboperms_group%`, `%pumboperms_weight%`, `%pumboperms_groups%` and `%pumboperms_meta:<key>%`
- `%perm_prefix%` and its siblings keep working as aliases
- Without PumboPerms, these placeholders stay as written, and groups fall back to permission nodes, `op-level-groups` and `default`
- `/tab info` and `/tab check` show PumboPerms status, rank and groups

# 2.1.0

- Added chat formats with group designs, hover and click on names, links, mentions and local chat
- Added name tags, sorting rules, an action bar, and numbers below names and in the tab list
- Added different designs by group, world, permission or placeholder
- Added per-player boss bars and custom join and quit messages
- Players can hide their own displays with `/tab scoreboard|bossbar|actionbar off`
- Added more placeholders, plus fallbacks with `%name|text%`
- Fixed `&#rrggbb` colors showing an extra character
- Fixed `/team` teams disappearing while the sidebar was on
- Fixed arrows and explosions not hurting players in the same group while the sidebar was on

New features are off by default. Turn them on in `config.yml`.
