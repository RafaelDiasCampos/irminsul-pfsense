use std::collections::HashMap;
use std::sync::Arc;

use anime_game_data::{AnimeGameData, Property, SkillType};
use anyhow::Result;
pub use auto_artifactarium::Achievement;
pub use auto_artifactarium::r#gen::protos::{AvatarInfo, Item};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::good::{self, fake_uninitialized_4th_line};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExportSettings {
    pub include_characters: bool,
    pub include_artifacts: bool,
    pub include_weapons: bool,
    pub include_materials: bool,
    pub fake_initialize_4th_line: bool,

    pub min_character_level: u32,
    pub min_character_ascension: u32,
    pub min_character_constellation: u32,

    pub min_artifact_level: u32,
    pub min_artifact_rarity: u32,

    pub min_weapon_level: u32,
    pub min_weapon_refinement: u32,
    pub min_weapon_ascension: u32,
    pub min_weapon_rarity: u32,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            include_characters: true,
            include_artifacts: true,
            include_weapons: true,
            include_materials: true,
            fake_initialize_4th_line: false,
            min_character_level: 1,
            min_character_ascension: 0,
            min_character_constellation: 0,
            min_artifact_level: 0,
            min_artifact_rarity: 5,
            min_weapon_level: 1,
            min_weapon_refinement: 0,
            min_weapon_ascension: 0,
            min_weapon_rarity: 3,
        }
    }
}

pub struct PlayerData {
    game_data: Arc<AnimeGameData>,
    achievements: Vec<Achievement>,
    characters: Vec<AvatarInfo>,
    items: Vec<Item>,

    character_equip_guid_map: HashMap<u64, u32>,
}

impl PlayerData {
    pub fn new(game_data: AnimeGameData) -> Self {
        Self::new_shared(Arc::new(game_data))
    }

    pub fn new_shared(game_data: Arc<AnimeGameData>) -> Self {
        Self {
            game_data,
            achievements: Vec::new(),
            characters: Vec::new(),
            items: Vec::new(),
            character_equip_guid_map: HashMap::new(),
        }
    }

    pub fn process_achievements(&mut self, achievements: &[Achievement]) {
        self.achievements = achievements.into();
    }

    pub fn process_characters(&mut self, avatars: &[AvatarInfo]) {
        self.character_equip_guid_map.clear();
        for avatar in avatars {
            if avatar.avatar_type == 1 && self.game_data.get_character(avatar.avatar_id).is_err() {
                tracing::warn!(
                    avatar_id = avatar.avatar_id,
                    "Character not found in game data; rebuild with updated game data"
                );
            }
            for guid in &avatar.equip_guid_list {
                self.character_equip_guid_map
                    .insert(*guid, avatar.avatar_id);
            }
        }
        self.characters = avatars.into();
    }

    pub fn process_items(&mut self, items: &[Item]) {
        self.items = items.into();
    }

    pub fn export_genshin_optimizer(&self, settings: &ExportSettings) -> Result<String> {
        let mut good = good::Good {
            format: "GOOD".to_string(),
            version: 3,
            source: "Irminsul".to_string(),
            characters: Vec::new(),
            artifacts: Vec::new(),
            weapons: Vec::new(),
            materials: HashMap::new(),
        };

        if settings.include_characters {
            good.characters = self.export_genshin_optimizer_characters(settings);
        }

        if settings.include_artifacts {
            good.artifacts = if settings.fake_initialize_4th_line {
                let artifacts = self.export_genshin_optimizer_artifacts(settings);
                fake_uninitialized_4th_line(artifacts)
            } else {
                self.export_genshin_optimizer_artifacts(settings)
            };
        }

        if settings.include_weapons {
            good.weapons = self.export_genshin_optimizer_weapons(settings);
        }

        if settings.include_materials {
            good.materials = self.export_genshin_optimizer_materials();
        }

        let json = serde_json::to_string(&good)?;
        tracing::trace!("{json}");
        Ok(json)
    }

    pub fn export_genshin_optimizer_characters(
        &self,
        settings: &ExportSettings,
    ) -> Vec<good::Character> {
        // TPS avatars are not normal characters and are excluded from export.
        let tps_avatar_ids: Vec<u32> = [
            self.game_data.get_tps_avatar_id_female(),
            self.game_data.get_tps_avatar_id_male(),
        ]
        .into_iter()
        .filter_map(Result::ok)
        .collect();

        self.characters
            .iter()
            .filter_map(|character| {
                if character.avatar_type != 1 || tps_avatar_ids.contains(&character.avatar_id) {
                    return None;
                }

                let name = self.game_data.get_character(character.avatar_id).ok()?;
                let level = character.prop_map.get(&4001).map(|prop| prop.val as u32)?;
                let ascension = character.prop_map.get(&1002).map(|prop| prop.val as u32)?;
                let constellation = character.talent_id_list.len() as u32;

                let mut auto = 1;
                let mut skill = 1;
                let mut burst = 1;
                let mut element = None;

                for (id, level) in &character.skill_level_map {
                    let Some(ty) = self.game_data.get_skill_type(*id).ok() else {
                        continue;
                    };
                    match ty {
                        SkillType::Auto => auto = *level,
                        SkillType::Skill => skill = *level,
                        SkillType::Burst => {
                            burst = *level;
                            element = self.game_data.get_skill_element(*id).ok().copied();
                        }
                    }
                }

                if level < settings.min_character_level
                    || ascension < settings.min_character_ascension
                    || constellation < settings.min_character_constellation
                {
                    return None;
                }

                // The Traveler is the only character that can change elements.
                // The GOOD format lets you optionally suffix the Traveler's
                // name with their element (e.g. `TravelerCryo`).
                let mut key = good::to_good_key(name);
                if key == good::TRAVELER_KEY
                    && let Some(element) = element
                {
                    key.push_str(element.as_ref());
                }

                Some(good::Character {
                    key,
                    level,
                    constellation,
                    ascension,
                    talent: good::TalentLevel { auto, skill, burst },
                })
            })
            .collect()
    }

    pub fn round(property: Property, value: f32) -> f32 {
        // The game rounds percentages to 0.1 and non percentages to whole numbers.
        if property.is_percentage() {
            (value * 10.).round() / 10.
        } else {
            value.round()
        }
    }

    pub fn export_genshin_optimizer_artifacts(
        &self,
        settings: &ExportSettings,
    ) -> Vec<good::Artifact> {
        self.items
            .iter()
            .filter_map(|item| {
                if !item.has_equip() {
                    return None;
                }
                let equip = item.equip();
                let location = self
                    .character_equip_guid_map
                    .get(&item.guid)
                    .and_then(|id| {
                        self.game_data
                            .get_character(*id)
                            .ok()
                            .map(|location| good::to_good_key(location).to_string())
                    })
                    .unwrap_or_default();

                if !equip.has_reliquary() {
                    return None;
                }
                let artifact_data = self.game_data.get_artifact(item.item_id).ok()?;
                let artifact = equip.reliquary();
                let mut substats: IndexMap<Property, (f32, f32)> = IndexMap::new();
                for substat_id in artifact.append_prop_id_list.iter() {
                    let Some(substat) = self.game_data.get_affix(*substat_id).ok() else {
                        continue;
                    };
                    let entry = substats
                        .entry(substat.property)
                        .or_insert((0., substat.value as f32));
                    entry.0 += substat.value as f32;
                }
                let substats = substats
                    .into_iter()
                    .map(|(property, (value, initial_value))| good::Substat {
                        key: property.good_name().to_string(),
                        value: Self::round(property, value),
                        initial_value: Self::round(property, initial_value),
                    })
                    .collect();
                let unactivated_substats = artifact
                    .unactivated_prop_id_list
                    .iter()
                    .filter_map(|substat_id| {
                        let substat = self.game_data.get_affix(*substat_id).ok()?;
                        Some(good::Substat {
                            key: substat.property.good_name().to_string(),
                            value: Self::round(substat.property, substat.value as f32),
                            initial_value: Self::round(substat.property, substat.value as f32),
                        })
                    })
                    .collect();
                let total_rolls = artifact.append_prop_id_list.len() as u32;

                let level = artifact.level - 1;
                let rarity = artifact_data.rarity;
                let astral_mark = artifact.starred;
                let elixir_crafted = !artifact.elixer_choices.is_empty();
                let main_stat_key = self
                    .game_data
                    .get_property(artifact.main_prop_id)
                    .ok()?
                    .good_name()
                    .to_string();

                if level < settings.min_artifact_level || rarity < settings.min_artifact_rarity {
                    return None;
                }

                Some(good::Artifact {
                    set_key: good::to_good_key(&artifact_data.set),
                    slot_key: artifact_data.slot.good_name().to_string(),
                    level,
                    rarity,
                    main_stat_key,
                    location,
                    lock: equip.is_locked,
                    substats,
                    total_rolls,
                    astral_mark,
                    elixir_crafted,
                    unactivated_substats,
                })
            })
            .collect()
    }

    pub fn export_genshin_optimizer_weapons(&self, settings: &ExportSettings) -> Vec<good::Weapon> {
        self.items
            .iter()
            .filter_map(|item| {
                if !item.has_equip() {
                    return None;
                }
                let equip = item.equip();
                let location = self
                    .character_equip_guid_map
                    .get(&item.guid)
                    .and_then(|id| {
                        self.game_data
                            .get_character(*id)
                            .ok()
                            .map(|location| good::to_good_key(location).to_string())
                    })
                    .unwrap_or_default();
                if !equip.has_weapon() {
                    return None;
                }
                let weapon_data = self.game_data.get_weapon(item.item_id).ok()?;
                let weapon = equip.weapon();
                let refinement = weapon
                    .affix_map
                    .values()
                    .cloned()
                    .next()
                    .unwrap_or_default()
                    + 1;

                let level = weapon.level;
                let ascension = weapon.promote_level;

                if level < settings.min_weapon_level
                    || refinement < settings.min_weapon_refinement
                    || ascension < settings.min_weapon_ascension
                    || weapon_data.rarity < settings.min_weapon_rarity
                {
                    return None;
                }

                Some(good::Weapon {
                    key: good::to_good_key(&weapon_data.name),
                    level,
                    ascension,
                    refinement,
                    location,
                    lock: equip.is_locked,
                })
            })
            .collect()
    }

    pub fn export_genshin_optimizer_materials(&self) -> HashMap<String, u32> {
        self.items
            .iter()
            .filter_map(|item| {
                if !item.has_material() {
                    return None;
                }
                let material = item.material();
                let name = self.game_data.get_material(item.item_id).ok()?;

                Some((good::to_good_key(name), material.count))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use auto_artifactarium::r#gen::protos::PropValue;

    fn avatar(
        id: u32,
        level: i64,
        ascension: i64,
        skills: [(u32, u32); 3],
        guid: u64,
    ) -> AvatarInfo {
        let mut avatar = AvatarInfo::new();
        avatar.avatar_id = id;
        avatar.avatar_type = 1;
        avatar.equip_guid_list.push(guid);
        for (id, value) in [(4001, level), (1002, ascension)] {
            let mut prop = PropValue::new();
            prop.val = value;
            avatar.prop_map.insert(id, prop);
        }
        avatar.skill_level_map.extend(skills);
        avatar
    }

    #[test]
    fn exports_new_7_3_characters_with_correct_talents_and_equipment() {
        let raw = include_bytes!(concat!(env!("OUT_DIR"), "/game_data.json"));
        let game_data = AnimeGameData::new_from_reader(raw.as_slice()).unwrap();
        let mut player = PlayerData::new(game_data);
        // Character and skill IDs from the version 7.3 login captures.
        // Use distinct synthetic levels and GUIDs to detect swapped talents
        // and equipment assignments without recording account data.
        player.process_characters(&[
            avatar(10000149, 90, 6, [(11491, 3), (11492, 7), (11495, 9)], 1),
            avatar(10000147, 70, 4, [(11471, 2), (11472, 4), (11475, 6)], 2),
        ]);

        let mut bow = Item::new();
        bow.item_id = 15502;
        bow.guid = 1;
        bow.mut_equip().mut_weapon().level = 80;
        let mut claymore = Item::new();
        claymore.item_id = 12502;
        claymore.guid = 2;
        claymore.mut_equip().mut_weapon().level = 60;
        player.process_items(&[bow, claymore]);

        let json = player
            .export_genshin_optimizer(&ExportSettings::default())
            .unwrap();
        let export: good::Good = serde_json::from_str(&json).unwrap();
        assert_eq!(export.characters.len(), 2);
        for (character, (key, level, ascension, auto, skill, burst)) in export
            .characters
            .iter()
            .zip([("Anastasya", 90, 6, 3, 7, 9), ("Danica", 70, 4, 2, 4, 6)])
        {
            assert_eq!(character.key, key);
            assert_eq!(character.level, level);
            assert_eq!(character.ascension, ascension);
            assert_eq!(character.constellation, 0);
            assert_eq!(
                (
                    character.talent.auto,
                    character.talent.skill,
                    character.talent.burst
                ),
                (auto, skill, burst)
            );
        }
        assert_eq!(export.weapons.len(), 2);
        assert_eq!(export.weapons[0].location, "Anastasya");
        assert_eq!(export.weapons[1].location, "Danica");
    }
}
