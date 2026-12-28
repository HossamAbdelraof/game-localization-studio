---
name: dialect-director
description: Classify game factions, character roles, and locations from wiki & game text first, then assign fitting Arabic dialects from the Studio accent library.
---

# Dialect Director Skill

## Stage 1: classify groups and places
Use short lowercase group tags and map each to an exact dialect `id` from `AVAILABLE DIALECTS`:
- protagonist (the player character), warriors, guards → `direct_arabic`
- pirates, sailors, hunters, thieves → `alexandrian`
- elders, old pilgrims → `egyptian_warm`
- villagers, smiths, merchants, couriers → `egyptian_cairene`
- caravan, circus, travellers → `levantine`
- eccentrics, scholars → `levantine`
- nobles, castle servants → `refined_arabic`
- shops, tablets, quests, items, journals, UI → `modern_standard`
Use any other dialect only when the game clearly calls for it.

## Stage 2: profile speaking characters
1. Only characters who actually speak in the game's dialogue.
2. Give `gender`, `arabic_name`, `bio` (behaviour and way of talking), `groups`, `place`.
3. Leave character `accent` empty whenever the group or place dialect fits.
4. Explain in Arabic, briefly, why you grouped characters this way.
