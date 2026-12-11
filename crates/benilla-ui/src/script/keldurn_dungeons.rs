//! Fork-owned desktop finder API. The snapshot is a mirror of server state; requests pass
//! synchronously through the normal typed script host and never simulate queue or travel results.

use mlua::{Lua, Table};

/// A request made by our desktop addon, validated again by the application before sending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DungeonIntent {
    Join {
        roles: u8,
        dungeons: Vec<u16>,
    },
    CallToArms {
        role: u8,
        dungeon: u16,
    },
    Leave,
    Counts,
    FindMore {
        dungeon: u16,
        tank: u8,
        healer: u8,
        damage: u8,
    },
    SetDestination(u16),
    Answer {
        id: u32,
        accept: bool,
    },
    Enter,
    Return,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DungeonEntryView {
    pub id: u16,
    pub name: String,
    pub min_level: u8,
    pub max_level: u8,
    pub eligible: bool,
    /// Solo queue counts, for the solo tab.
    pub solo_text: String,
    /// Group queue counts, for the party tab.
    pub group_text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DungeonProposalView {
    pub id: u32,
    pub dungeon: u16,
    pub role: u8,
    pub seconds: u32,
    pub answered: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DungeonCompletionView {
    pub dungeon: u16,
    pub bags: u32,
    pub insignias: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DungeonSnapshot {
    pub available: bool,
    pub roles_allowed: u8,
    pub queued: bool,
    pub solo_damage_queue: bool,
    pub queue_locked: bool,
    pub queue_roles: u8,
    pub queued_dungeons: Vec<u16>,
    pub busy: bool,
    pub in_group: bool,
    pub leader: bool,
    pub party_members: u8,
    pub raid: bool,
    pub can_enter: bool,
    pub can_return: bool,
    pub status_text: String,
    pub notice: Option<String>,
    pub catalog: Vec<DungeonEntryView>,
    pub proposal: Option<DungeonProposalView>,
    pub completion: Option<DungeonCompletionView>,
}

impl DungeonSnapshot {
    /// Local structural/capability checks. The server remains authoritative about gameplay rules.
    pub fn validate(&self, intent: &DungeonIntent) -> Result<(), &'static str> {
        if !self.available {
            return Err("Dungeon finder is unavailable.");
        }
        if self.busy {
            return Err("Waiting for the server; try again shortly.");
        }
        match intent {
            DungeonIntent::Join { roles, dungeons } => {
                self.validate_join(*roles, dungeons, false)?;
            }
            DungeonIntent::CallToArms { role, dungeon } => {
                if !matches!(role, 1 | 2 | 4) {
                    return Err("Choose an available role.");
                }
                let can_replace_queue = self.solo_damage_queue && matches!(role, 1 | 2);
                self.validate_join(*role, std::slice::from_ref(dungeon), can_replace_queue)?;
            }
            DungeonIntent::FindMore {
                dungeon,
                tank,
                healer,
                damage,
            } => {
                if self.queue_locked {
                    return Err("The finder cooldown has not expired.");
                }
                self.validate_group_destination(*dungeon)?;
                if self.queued {
                    return Err("Stop the current search first.");
                }
                let needed = u16::from(*tank) + u16::from(*healer) + u16::from(*damage);
                if *tank > 1
                    || *healer > 1
                    || *damage > 3
                    || needed == 0
                    || needed > u16::from(5u8.saturating_sub(self.party_members))
                {
                    return Err("Choose roles that fit the open party slots.");
                }
            }
            DungeonIntent::SetDestination(dungeon) => {
                self.validate_group_destination(*dungeon)?;
                if self.queued {
                    return Err("Stop the current search first.");
                }
            }
            DungeonIntent::Leave if !self.queued => return Err("No active queue."),
            DungeonIntent::Answer { id, .. } => {
                if !self
                    .proposal
                    .as_ref()
                    .is_some_and(|p| p.id == *id && !p.answered && p.seconds != 0)
                {
                    return Err("This proposal is no longer available.");
                }
            }
            DungeonIntent::Enter if !self.can_enter => {
                return Err("No dungeon travel is available.")
            }
            DungeonIntent::Return if !self.can_return => {
                return Err("No return point is available.")
            }
            _ => {}
        }
        Ok(())
    }

    fn validate_join(
        &self,
        roles: u8,
        dungeons: &[u16],
        can_replace_queue: bool,
    ) -> Result<(), &'static str> {
        if self.queue_locked {
            return Err("The finder cooldown has not expired.");
        }
        if self.in_group {
            return Err("Use group search while in a party.");
        }
        if self.proposal.is_some() || (self.queued && !can_replace_queue) {
            return Err("A queue or proposal is already active.");
        }
        if roles == 0 || roles & !self.roles_allowed != 0 || roles & !7 != 0 {
            return Err("Choose an available role.");
        }
        if !(1..=3).contains(&dungeons.len())
            || (dungeons.contains(&0) && dungeons.len() != 1)
            || dungeons
                .iter()
                .enumerate()
                .any(|(i, id)| dungeons[..i].contains(id))
        {
            return Err("Choose up to three dungeons, or Random alone.");
        }
        if dungeons
            .iter()
            .any(|id| !self.catalog.iter().any(|d| d.id == *id && d.eligible))
        {
            return Err("A selected dungeon is unavailable.");
        }
        Ok(())
    }

    fn validate_group_destination(&self, dungeon: u16) -> Result<(), &'static str> {
        if !self.in_group || !self.leader || self.raid {
            return Err("A party leader must make this request.");
        }
        if dungeon == 0 || !self.catalog.iter().any(|d| d.id == dungeon && d.eligible) {
            return Err("Choose an available party dungeon.");
        }
        Ok(())
    }

    fn table(&self, lua: &Lua) -> mlua::Result<Table> {
        let table = lua.create_table()?;
        table.set("available", self.available)?;
        table.set("roles_allowed", self.roles_allowed)?;
        table.set("queued", self.queued)?;
        table.set("queue_locked", self.queue_locked)?;
        table.set("queue_roles", self.queue_roles)?;
        let queued = lua.create_table()?;
        for (i, id) in self.queued_dungeons.iter().enumerate() {
            queued.set(i + 1, *id)?;
        }
        table.set("queued_dungeons", queued)?;
        table.set("busy", self.busy)?;
        table.set("in_group", self.in_group)?;
        table.set("leader", self.leader)?;
        table.set("party_members", self.party_members)?;
        table.set("raid", self.raid)?;
        table.set("can_enter", self.can_enter)?;
        table.set("can_return", self.can_return)?;
        if !self.status_text.is_empty() {
            table.set("status_text", self.status_text.clone())?;
        }
        table.set("notice", self.notice.clone())?;
        let entries = lua.create_table()?;
        for (i, d) in self.catalog.iter().enumerate() {
            let row = lua.create_table()?;
            row.set("id", d.id)?;
            row.set("name", d.name.clone())?;
            row.set("min_level", d.min_level)?;
            row.set("max_level", d.max_level)?;
            row.set("eligible", d.eligible)?;
            row.set("solo_text", d.solo_text.clone())?;
            row.set("group_text", d.group_text.clone())?;
            entries.set(i + 1, row)?;
        }
        table.set("catalog", entries)?;
        if let Some(p) = &self.proposal {
            let row = lua.create_table()?;
            row.set("id", p.id)?;
            row.set("dungeon", p.dungeon)?;
            row.set("role", p.role)?;
            row.set(
                "role_text",
                match p.role {
                    1 => "Tank",
                    2 => "Healer",
                    _ => "Damage",
                },
            )?;
            row.set("seconds", p.seconds)?;
            row.set("answered", p.answered)?;
            table.set("proposal", row)?;
        }
        if let Some(c) = &self.completion {
            let row = lua.create_table()?;
            row.set("dungeon", c.dungeon)?;
            row.set("bags", c.bags)?;
            row.set("insignias", c.insignias)?;
            table.set("completion", row)?;
        }
        Ok(table)
    }
}

impl super::UiScript {
    pub fn set_dungeon_snapshot(&self, snapshot: DungeonSnapshot) {
        self.lua().set_app_data(snapshot);
    }

    pub fn dungeon_snapshot(&self) -> DungeonSnapshot {
        self.lua()
            .app_data_ref::<DungeonSnapshot>()
            .map(|s| s.clone())
            .unwrap_or_default()
    }
}

pub(super) fn install(lua: &Lua) -> mlua::Result<()> {
    lua.set_app_data(DungeonSnapshot::default());
    lua.globals().set(
        "KeldurnFinderSnapshot",
        lua.create_function(|lua, ()| {
            lua.app_data_ref::<DungeonSnapshot>()
                .expect("finder snapshot")
                .table(lua)
        })?,
    )?;
    lua.globals().set(
        "KeldurnFinderAction",
        lua.create_function(|lua, (action, args): (String, Option<Table>)| {
            let args = args.unwrap_or(lua.create_table()?);
            let intent = match action.as_str() {
                "join" => DungeonIntent::Join {
                    roles: args.get("roles")?,
                    dungeons: args
                        .get::<Table>("dungeons")?
                        .sequence_values()
                        .collect::<mlua::Result<Vec<u16>>>()?,
                },
                "call_to_arms" => DungeonIntent::CallToArms {
                    role: args.get("role")?,
                    dungeon: args.get("dungeon")?,
                },
                "leave" => DungeonIntent::Leave,
                "counts" => DungeonIntent::Counts,
                "find_more" => DungeonIntent::FindMore {
                    dungeon: args.get("dungeon")?,
                    tank: args.get("tank")?,
                    healer: args.get("healer")?,
                    damage: args.get("damage")?,
                },
                "destination" => DungeonIntent::SetDestination(args.get("dungeon")?),
                "answer" => DungeonIntent::Answer {
                    id: args.get("id")?,
                    accept: args.get("accept")?,
                },
                "enter" => DungeonIntent::Enter,
                "return" => DungeonIntent::Return,
                _ => return Ok((false, Some("Unknown finder action.".to_owned()))),
            };
            let snapshot = lua
                .app_data_ref::<DungeonSnapshot>()
                .expect("finder snapshot")
                .clone();
            if let Err(reason) = snapshot.validate(&intent) {
                return Ok((false, Some(reason.to_owned())));
            }
            super::calls::submit(lua, super::ScriptCall::KeldurnDungeon(intent))?;
            Ok((true, None::<String>))
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::{ScriptCall, UiScript};

    fn available() -> DungeonSnapshot {
        DungeonSnapshot {
            available: true,
            roles_allowed: 7,
            catalog: (0..=4)
                .map(|id| DungeonEntryView {
                    id,
                    name: format!("Fixture {id}"),
                    min_level: 10,
                    max_level: 60,
                    eligible: true,
                    solo_text: String::new(),
                    group_text: String::new(),
                })
                .collect(),
            ..Default::default()
        }
    }

    fn addon() -> UiScript {
        let mut script = UiScript::new().unwrap();
        script.keep_calls();
        script
            .run(
                r#"
                UISpecialFrames = {}
                SlashCmdList = {}
                function SetItemRef(link, text, button)
                    forwardedLink = link .. ":" .. text .. ":" .. button
                end
                "#,
            )
            .unwrap();
        let fixture = crate::framexml::parse(r#"<Ui>
            <Font name="GameFontHighlight" font="Fonts\FRIZQT__.TTF" virtual="true"><FontHeight><AbsValue val="12"/></FontHeight></Font>
            <Button name="UIPanelButtonTemplate" virtual="true"><NormalFont inherits="GameFontHighlight"/></Button>
            <CheckButton name="UICheckButtonTemplate" virtual="true"/>
        </Ui>"#).unwrap();
        assert!(crate::loader::load(&script, &fixture, &|_| None)
            .errors
            .is_empty());
        script
            .run(include_str!(
                "../../../keldurn-plus/addons/KeldurnFinder/KeldurnFinder.lua"
            ))
            .unwrap();
        script
    }

    #[test]
    fn unavailable_invalid_roles_selection_and_stale_proposals_send_nothing() {
        let mut script = UiScript::new().unwrap();
        script.keep_calls();
        assert!(!script
            .eval::<bool>("return KeldurnFinderAction('join',{roles=4,dungeons={1}})")
            .unwrap());
        let mut state = available();
        state.roles_allowed = 4;
        script.set_dungeon_snapshot(state);
        for request in [
            "'join',{roles=1,dungeons={1}}",
            "'join',{roles=4,dungeons={}}",
            "'join',{roles=4,dungeons={1,2,3,4}}",
            "'join',{roles=4,dungeons={1,1}}",
            "'join',{roles=4,dungeons={0,1}}",
            "'join',{roles=4,dungeons={99}}",
            "'answer',{id=1,accept=true}",
            "'enter'",
            "'return'",
            "'leave'",
            "'unknown'",
        ] {
            assert!(
                !script
                    .eval::<bool>(&format!("return KeldurnFinderAction({request})"))
                    .unwrap(),
                "{request}"
            );
        }
        assert!(script.take_script_calls().is_empty());
        assert!(script
            .run("KeldurnFinderAction('join',{roles={},dungeons={1}})")
            .is_err());
    }

    #[test]
    fn typed_requests_do_not_optimistically_change_server_state() {
        let mut script = UiScript::new().unwrap();
        script.keep_calls();
        script.set_dungeon_snapshot(available());
        assert!(script
            .eval::<bool>("return KeldurnFinderAction('join',{roles=5,dungeons={1,2}})")
            .unwrap());
        assert_eq!(
            script.take_script_calls(),
            vec![ScriptCall::KeldurnDungeon(DungeonIntent::Join {
                roles: 5,
                dungeons: vec![1, 2]
            })]
        );
        assert!(!script.dungeon_snapshot().queued);
        let mut state = available();
        state.proposal = Some(DungeonProposalView {
            id: 21,
            dungeon: 1,
            role: 4,
            seconds: 25,
            answered: false,
        });
        script.set_dungeon_snapshot(state);
        assert!(script
            .eval::<bool>("return KeldurnFinderAction('answer',{id=21,accept=false})")
            .unwrap());
        assert_eq!(
            script.take_script_calls(),
            vec![ScriptCall::KeldurnDungeon(DungeonIntent::Answer {
                id: 21,
                accept: false
            })]
        );
        assert!(!script.dungeon_snapshot().proposal.unwrap().answered);
    }

    #[test]
    fn call_to_arms_chat_links_join_with_the_advertised_role_and_dungeon() {
        let mut script = addon();
        script.set_screen_size(800.0, 600.0);
        script.set_dungeon_snapshot(available());
        script
            .run(
                r#"
                local chat = CreateFrame("ScrollingMessageFrame", "CTAChat")
                chat:SetPoint("BOTTOMLEFT", 0, 0)
                chat:SetWidth(430)
                chat:SetHeight(120)
                chat:SetScript("OnHyperlinkClick", function()
                    SetItemRef(arg1, arg2, arg3)
                end)
                "#,
            )
            .unwrap();
        script.resolve();
        let chat = script.model_ref().arena.lookup("CTAChat").unwrap();
        script.set_link_spans(vec![(
            chat,
            crate::layout::Rect::new(20.0, 10.0, 34.0, 60.0),
            "keldurnlfg:join:1:0".to_owned(),
            "|cff66ccff|Hkeldurnlfg:join:1:0|h[Join now]|h|r".to_owned(),
        )]);
        for button in ["RightButton", "LeftButton"] {
            script.mouse_button(30.0, 25.0, button, true);
            script.mouse_button(30.0, 25.0, button, false);
            let calls = script.take_script_calls();
            if button == "LeftButton" {
                assert!(
                    calls.contains(&ScriptCall::KeldurnDungeon(DungeonIntent::CallToArms {
                        role: 1,
                        dungeon: 0,
                    })),
                    "{calls:?}"
                );
            } else {
                assert!(calls.is_empty(), "{calls:?}");
            }
        }
        script
            .run(
                r#"
                SetItemRef("keldurnlfg:join:2:3", "[Join now]", "LeftButton")
                SetItemRef("keldurnlfg:join:3:0", "[Join now]", "LeftButton")
                SetItemRef("keldurnlfg:join:1:65536", "[Join now]", "LeftButton")
                "#,
            )
            .unwrap();
        assert_eq!(
            script.take_script_calls(),
            vec![ScriptCall::KeldurnDungeon(DungeonIntent::CallToArms {
                role: 2,
                dungeon: 3,
            })],
        );
        assert!(script.eval::<bool>("return forwardedLink == nil").unwrap());
        script
            .run(r#"SetItemRef("item:7073", "[Broken Fang]", "LeftButton")"#)
            .unwrap();
        assert_eq!(
            script.eval::<String>("return forwardedLink").unwrap(),
            "item:7073:[Broken Fang]:LeftButton"
        );
        let mut state = available();
        state.busy = true;
        script.set_dungeon_snapshot(state);
        script
            .run(r#"SetItemRef("keldurnlfg:join:1:0", "[Join now]", "LeftButton")"#)
            .unwrap();
        assert!(script.take_script_calls().is_empty());
        assert_eq!(
            script
                .eval::<String>("return KeldurnFinderFrame.notice:GetText()")
                .unwrap(),
            "Waiting for the server; try again shortly."
        );
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    #[test]
    fn original_addon_loads_refreshes_and_surfaces_server_refusals_without_errors() {
        let mut script = addon();
        let mut state = available();
        state.status_text = "Queued · fixture".to_owned();
        state.notice = Some("Finish combat before travelling.".to_owned());
        state.queued = true;
        script.set_dungeon_snapshot(state);
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        assert_eq!(
            script
                .eval::<String>("return KeldurnFinderFrame.status:GetText()")
                .unwrap(),
            "Queued · fixture"
        );
        assert_eq!(
            script
                .eval::<String>("return KeldurnFinderFrame.notice:GetText()")
                .unwrap(),
            "Finish combat before travelling."
        );
        script.run("KeldurnFinderFrame.leave:Click()").unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::Leave)));
        script.set_dungeon_snapshot(DungeonSnapshot::default());
        script.tick(0.3);
        assert!(!script
            .eval::<bool>("return KeldurnFinderProposal:IsShown()")
            .unwrap());
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    #[test]
    fn desktop_clicks_bound_selection_and_use_current_proposal_id() {
        let mut script = addon();
        script.set_dungeon_snapshot(available());
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        script.run("for i=2,5 do KeldurnFinderFrame.solo.rows[i].button:Click() end; KeldurnFinderFrame.solo.queue:Click()").unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::Join {
                roles: 4,
                dungeons: vec![1, 2, 3]
            })));
        assert_eq!(
            script
                .eval::<String>("return KeldurnFinderFrame.notice:GetText()")
                .unwrap(),
            "Select at most three dungeons."
        );
        let mut state = available();
        state.proposal = Some(DungeonProposalView {
            id: 91,
            dungeon: 2,
            role: 2,
            seconds: 20,
            answered: false,
        });
        script.set_dungeon_snapshot(state);
        script.tick(0.3);
        assert!(script
            .eval::<bool>("return KeldurnFinderProposal:IsShown()")
            .unwrap());
        script.run("KeldurnFinderProposal.accept:Click()").unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::Answer {
                id: 91,
                accept: true
            })));
        let mut state = available();
        state.proposal = Some(DungeonProposalView {
            id: 92,
            dungeon: 3,
            role: 4,
            seconds: 15,
            answered: false,
        });
        script.set_dungeon_snapshot(state);
        script.tick(0.3);
        script.run("KeldurnFinderProposal.decline:Click()").unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::Answer {
                id: 92,
                accept: false
            })));
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    #[test]
    fn party_actions_require_leadership_and_respect_open_slots() {
        let mut script = UiScript::new().unwrap();
        script.keep_calls();
        let mut state = available();
        state.in_group = true;
        state.party_members = 3;
        script.set_dungeon_snapshot(state.clone());
        assert!(!script
            .eval::<bool>(
                "return KeldurnFinderAction('find_more',{dungeon=1,tank=1,healer=0,damage=1})"
            )
            .unwrap());
        state.leader = true;
        script.set_dungeon_snapshot(state);
        assert!(!script
            .eval::<bool>(
                "return KeldurnFinderAction('find_more',{dungeon=1,tank=1,healer=1,damage=3})"
            )
            .unwrap());
        assert!(script
            .eval::<bool>(
                "return KeldurnFinderAction('find_more',{dungeon=1,tank=1,healer=0,damage=1})"
            )
            .unwrap());
        assert!(script
            .eval::<bool>("return KeldurnFinderAction('destination',{dungeon=2})")
            .unwrap());
        assert_eq!(
            script.take_script_calls(),
            vec![
                ScriptCall::KeldurnDungeon(DungeonIntent::FindMore {
                    dungeon: 1,
                    tank: 1,
                    healer: 0,
                    damage: 1
                }),
                ScriptCall::KeldurnDungeon(DungeonIntent::SetDestination(2))
            ]
        );
    }

    #[test]
    fn a_completion_never_hides_later_travel_or_finder_refusals() {
        let mut script = addon();
        let mut state = available();
        state.completion = Some(DungeonCompletionView {
            dungeon: 1,
            bags: 2,
            insignias: 5,
        });
        script.set_dungeon_snapshot(state.clone());
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        assert!(script
            .eval::<String>("return KeldurnFinderFrame.notice:GetText()")
            .unwrap()
            .starts_with("Completed:"));
        for refusal in [
            "Travel cooldown: 30 seconds.",
            "The server rejected a role for your class.",
        ] {
            state.notice = Some(refusal.to_owned());
            script.set_dungeon_snapshot(state.clone());
            script.tick(0.3);
            assert_eq!(
                script
                    .eval::<String>("return KeldurnFinderFrame.notice:GetText()")
                    .unwrap(),
                refusal
            );
        }
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    #[test]
    fn level_or_catalog_changes_release_obsolete_local_selections() {
        let mut script = addon();
        let mut state = available();
        script.set_dungeon_snapshot(state.clone());
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        script
            .run("for i=2,4 do KeldurnFinderFrame.solo.rows[i].button:Click() end")
            .unwrap();
        for entry in &mut state.catalog {
            entry.eligible = entry.id == 4;
        }
        script.set_dungeon_snapshot(state);
        script.tick(0.3);
        assert!(script
            .eval::<bool>(
                "local rows = KeldurnFinderFrame.solo.rows; \
                 return rows[1].id == 4 and rows[1].button:IsShown() and rows[1].text:IsShown() \
                 and not rows[2].button:IsShown() and not rows[2].text:IsShown()"
            )
            .unwrap());
        script
            .run("KeldurnFinderFrame.solo.rows[1].button:Click(); KeldurnFinderFrame.solo.queue:Click()")
            .unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::Join {
                roles: 4,
                dungeons: vec![4]
            })));
        let mut replacement = available();
        replacement.catalog.retain(|entry| entry.id == 2);
        script.set_dungeon_snapshot(replacement);
        script.tick(0.3);
        script
            .run("KeldurnFinderFrame.solo.rows[1].button:Click(); KeldurnFinderFrame.solo.queue:Click()")
            .unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::Join {
                roles: 4,
                dungeons: vec![2]
            })));
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    /// The solo tab offers only the roles the class may queue as: a warrior (tank and damage)
    /// cannot tick Healer, and a disabled box swallows the click.
    #[test]
    fn solo_roles_follow_the_class_and_keep_up_to_three_dungeons() {
        let mut script = addon();
        let mut state = available();
        state.roles_allowed = 5;
        script.set_dungeon_snapshot(state);
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        assert_eq!(
            script
                .eval::<String>("return KeldurnFinderFrame.CurrentTab()")
                .unwrap(),
            "solo"
        );
        assert!(script
            .eval::<bool>(
                "local r = KeldurnFinderFrame.solo.roles; \
                 return r[1].button:IsEnabled() == 1 and r[2].button:IsEnabled() ~= 1 \
                 and r[3].button:IsEnabled() == 1"
            )
            .unwrap());
        script
            .run(
                "local f = KeldurnFinderFrame.solo; f.roles[2].button:Click(); \
                 f.roles[1].button:Click(); f.rows[2].button:Click(); f.rows[3].button:Click(); \
                 f.queue:Click()",
            )
            .unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::Join {
                roles: 5,
                dungeons: vec![1, 2]
            })));
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    /// The party tab is a different request: the leader ticks the roles the party still needs
    /// (any role, whatever the leader's class) and exactly one dungeon, and the solo tab's
    /// choices stay apart from it.
    #[test]
    fn the_party_tab_picks_one_dungeon_and_the_roles_still_missing() {
        let mut script = addon();
        let mut state = available();
        state.roles_allowed = 5;
        script.set_dungeon_snapshot(state.clone());
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        script
            .run("KeldurnFinderFrame.solo.rows[2].button:Click(); KeldurnFinderFrame.solo.rows[3].button:Click()")
            .unwrap();
        // Out of a party, the party tab explains itself and offers nothing to click.
        script.run("KeldurnFinderFrame.SelectTab('party')").unwrap();
        script.tick(0.3);
        assert!(script
            .eval::<bool>(
                "local f = KeldurnFinderFrame.party; return f:IsShown() \
                 and not KeldurnFinderFrame.solo:IsShown() and f.queue:IsEnabled() ~= 1 \
                 and f.roles[2].button:IsEnabled() ~= 1 and f.rows[1].button:IsEnabled() ~= 1"
            )
            .unwrap());
        // Joining a party as its leader moves the finder to the party tab.
        script.run("KeldurnFinderFrame.SelectTab('solo')").unwrap();
        state.in_group = true;
        state.leader = true;
        state.party_members = 3;
        script.set_dungeon_snapshot(state.clone());
        script.tick(0.3);
        assert_eq!(
            script
                .eval::<String>("return KeldurnFinderFrame.CurrentTab()")
                .unwrap(),
            "party"
        );
        assert!(script
            .eval::<bool>(
                "local f = KeldurnFinderFrame.party; \
                 return f.rows[1].id == 1 and f.roles[2].button:IsEnabled() == 1 \
                 and f.queue:IsEnabled() ~= 1 \
                 and KeldurnFinderFrame.solo.queue:IsEnabled() ~= 1"
            )
            .unwrap());
        script
            .run(
                "local f = KeldurnFinderFrame.party; f.rows[1].button:Click(); \
                 f.rows[2].button:Click(); f.roles[2].button:Click(); f.roles[3].button:Click()",
            )
            .unwrap();
        script.tick(0.3);
        assert!(script
            .eval::<bool>(
                "local f = KeldurnFinderFrame.party; \
                 return f.rows[1].button:GetChecked() ~= 1 and f.rows[2].button:GetChecked() == 1"
            )
            .unwrap());
        assert_eq!(
            script
                .eval::<String>("return KeldurnFinderFrame.party.listCaption:GetText()")
                .unwrap(),
            "Choose one dungeon. Open slots: 2 · search for Tank: 0, Heal: 1, DD: 1."
        );
        script
            .run("KeldurnFinderFrame.party.queue:Click()")
            .unwrap();
        assert!(script
            .take_script_calls()
            .contains(&ScriptCall::KeldurnDungeon(DungeonIntent::FindMore {
                dungeon: 2,
                tank: 0,
                healer: 1,
                damage: 1
            })));
        // Leaving the party brings back the solo tab with its own choices intact.
        state.in_group = false;
        state.leader = false;
        state.party_members = 0;
        script.set_dungeon_snapshot(state);
        script.tick(0.3);
        assert!(script
            .eval::<bool>(
                "local f = KeldurnFinderFrame.solo; return KeldurnFinderFrame.CurrentTab() == 'solo' \
                 and f.rows[2].button:GetChecked() == 1 and f.rows[3].button:GetChecked() == 1"
            )
            .unwrap());
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    /// Each dungeon tab shows its own queue: solo counts on the solo tab, group counts on the
    /// party tab.
    #[test]
    fn each_tab_shows_only_its_own_queue_counts() {
        let mut script = addon();
        let mut state = available();
        for entry in &mut state.catalog {
            entry.solo_text = "Solo queue · Tank: 1, Heal: 0, DD: 3".to_owned();
            entry.group_text = "Group queue · Tank: 0, Heal: 1, DD: 0".to_owned();
        }
        script.set_dungeon_snapshot(state);
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        let row_text = |script: &UiScript, panel: &str| {
            script
                .eval::<String>(&format!(
                    "return KeldurnFinderFrame.{panel}.rows[2].text:GetText()"
                ))
                .unwrap()
        };
        assert_eq!(
            row_text(&script, "solo"),
            "[10 - 60] Fixture 1\nSolo queue · Tank: 1, Heal: 0, DD: 3"
        );
        assert_eq!(
            row_text(&script, "party"),
            "[10 - 60] Fixture 2\nGroup queue · Tank: 0, Heal: 1, DD: 0"
        );
        // Random has no level range of its own.
        assert!(script
            .eval::<String>("return KeldurnFinderFrame.solo.rows[1].text:GetText()")
            .unwrap()
            .starts_with("Fixture 0\n"));
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    /// A party member who does not lead sees why the party search is closed to them.
    #[test]
    fn only_the_leader_may_search_for_the_party() {
        let mut script = addon();
        let mut state = available();
        state.in_group = true;
        state.party_members = 2;
        script.set_dungeon_snapshot(state);
        script.run("SlashCmdList.KELDURNFINDER()").unwrap();
        script.tick(0.3);
        assert!(script
            .eval::<bool>(
                "local f = KeldurnFinderFrame.party; return f:IsShown() \
                 and f.hint:GetText() == 'Only the party leader can search for players.' \
                 and f.queue:IsEnabled() ~= 1 and f.destination:IsEnabled() ~= 1 \
                 and f.roles[1].button:IsEnabled() ~= 1"
            )
            .unwrap());
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }

    /// The finder opens from a minimap button, as native Keldurn's own: it rides the minimap rim
    /// at the per-character saved angle (applied on its ADDON_LOADED) and turns green while queued.
    #[test]
    fn the_minimap_button_opens_the_finder_and_keeps_its_saved_angle() {
        let mut script = UiScript::new().unwrap();
        script.keep_calls();
        script.run("UISpecialFrames={}; SlashCmdList={}").unwrap();
        let fixture = crate::framexml::parse(r#"<Ui>
            <Font name="GameFontHighlight" font="Fonts\FRIZQT__.TTF" virtual="true"><FontHeight><AbsValue val="12"/></FontHeight></Font>
            <Button name="UIPanelButtonTemplate" virtual="true"><NormalFont inherits="GameFontHighlight"/></Button>
            <CheckButton name="UICheckButtonTemplate" virtual="true"/>
            <Frame name="Minimap" parent="UIParent">
                <Size><AbsDimension x="140" y="140"/></Size>
                <Anchors><Anchor point="CENTER"/></Anchors>
            </Frame>
        </Ui>"#).unwrap();
        assert!(crate::loader::load(&script, &fixture, &|_| None)
            .errors
            .is_empty());
        script
            .run(include_str!(
                "../../../keldurn-plus/addons/KeldurnFinder/KeldurnFinder.lua"
            ))
            .unwrap();
        assert!(script
            .eval::<bool>("return KeldurnFinderMinimapButton:GetParent() == Minimap")
            .unwrap());
        // Default spot: lower right of the rim, where native Keldurn puts its button.
        assert!(script
            .eval::<bool>(
                "local p,rel,rp,x,y=KeldurnFinderMinimapButton:GetPoint(1); \
                 return p=='CENTER' and rel==Minimap and x>60 and y<-30"
            )
            .unwrap());
        script.run("KeldurnFinderMinimapButton:Click()").unwrap();
        assert!(script
            .eval::<bool>("return KeldurnFinderFrame:IsShown()")
            .unwrap());
        script.run("KeldurnFinderMinimapButton:Click()").unwrap();
        assert!(!script
            .eval::<bool>("return KeldurnFinderFrame:IsShown()")
            .unwrap());
        // The saved angle arrives after the file ran; ADDON_LOADED re-places the button.
        script.run("KeldurnFinderMinimapAngle=180").unwrap();
        script.fire_event(
            "ADDON_LOADED",
            vec![crate::script::ScriptValue::Str("KeldurnFinder".into())],
        );
        assert!(script
            .eval::<bool>(
                "local _,_,_,x,y=KeldurnFinderMinimapButton:GetPoint(1); \
                 return math.abs(x-80)<0.01 and math.abs(y)<0.01"
            )
            .unwrap());
        let mut state = available();
        state.queued = true;
        script.set_dungeon_snapshot(state);
        script.tick(0.3);
        assert!(script
            .eval::<bool>("local r,g=KeldurnFinderMinimapButton.icon:GetVertexColor(); return r<0.5 and g>0.9")
            .unwrap());
        assert!(script.errors().is_empty(), "{:?}", script.errors());
    }
}
