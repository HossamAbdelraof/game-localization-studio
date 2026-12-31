---
name: dialect-director
description: Study any video game from its dialogue files and wiki first, then cast factions, roles, regions, and speaking characters across the full 12-dialect Studio library.
---

# Dialect Director Skill

## Core Principle
Every game has its own world, tone, era, and geography. Choose dialects to fit **this specific game's** worldbuilding and character archetypes — never force a fixed template onto games that do not match it.

## Stage 1: Classify Groups and Places
Pick exact dialect IDs from `AVAILABLE DIALECTS` (all 12 built-in options):
- `modern_standard`: UI, menus, shops, quest logs, item descriptions, tablets, codex, tutorials.
- `direct_arabic`: protagonists, stoic warriors, soldiers, knights, guards, commanders.
- `refined_arabic`: nobles, diplomats, royalty's court, castle servants, cultured elites.
- `classical_dramatic`: ancient gods, kings, mages, sages, mythic bosses, prophecies.
- `egyptian_cairene`: everyday villagers, smiths, couriers, townsfolk, ordinary merchants.
- `egyptian_warm`: elders, grandparents, healers, old pilgrims, gentle caretakers.
- `egyptian_street`: tavern regulars, rogues, brawlers, street hustlers, smugglers.
- `alexandrian`: pirates, sailors, harbor folk, fishermen, coastal raiders.
- `saidi`: proud mountain/southern guards, rural clans, stern traditional fighters.
- `levantine`: traveling caravans, circus/performers, cheerful nomads, eccentric inventors/scholars.
- `gulf`: desert traders, oasis tribes, generous travelers, horse/caravan masters.
- `maghrebi_light`: distant sea travelers, exotic foreigners, mysterious outsiders from far lands.

Guidelines:
- Use short lowercase tags for `group_accents` and `place_accents`.
- Keep dialect variety balanced and readable: use 3–6 main dialects per game unless the cast clearly spans more cultures.
- Assign dialects that contrast factions cleanly (e.g., coastal vs desert vs court vs street vs mythic).

## Stage 2: Profile Speaking Characters
1. Include **only** characters (or speaking collective groups) with `dialogue_lines > 0` after calling `verify_speakers`.
2. Fill `arabic_name`, `gender`, `role`, `bio` (1–2 English sentences describing temperament and speech habits), `groups`, and `place`.
3. Leave character `accent` empty (`""`) whenever their group or place dialect already fits; set a specific `accent` ID only when that individual breaks from their group/region.
4. Write concise Arabic reasoning (`thought`) explaining how the game's setting drove your casting choices.
