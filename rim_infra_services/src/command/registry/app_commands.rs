//! App commands: built-in commands the client runs itself. The server never lists, runs or
//! offers them to an agent; it knows their ids so that user and workspace keybinds can name them.

use rim_services::command::dto::{
    CommandDefinitionDto, CommandExecutionTargetDto, CommandSourceKindDto,
};
use rim_services::command::sensitivity::CommandSensitivityDto;
use rim_services::command::verb::TypedVerb;

use super::category;

/// One app command: its id, the title the client shows, its category and whether a keybind may
/// name it.
pub(crate) struct AppCommand {
    /// The command id.
    pub(crate) id: &'static str,
    /// The title the client shows.
    pub(crate) title: &'static str,
    /// One of [`category::ALL`].
    pub(crate) category: &'static str,
    /// Whether a keybind may name it.
    pub(crate) keybind_capable: bool,
}

const fn app(id: &'static str, title: &'static str, category: &'static str) -> AppCommand {
    AppCommand {
        id,
        title,
        category,
        keybind_capable: true,
    }
}

/// Every app command the server knows.
pub(crate) const APP_COMMANDS: &[AppCommand] = &[
    app(
        "workspace.show_shortcuts",
        "Show keyboard shortcuts",
        category::VIEW,
    ),
    app(
        "workspace.toggle_vim_mode",
        "Toggle Vim mode",
        category::VIEW,
    ),
    app(
        "workspace.previous_unread_channel",
        "Previous unread conversation",
        category::NAVIGATION,
    ),
    app(
        "workspace.navigate_panel_left",
        "Focus the pane to the left",
        category::NAVIGATION,
    ),
    app(
        "workspace.navigate_panel_right",
        "Focus the pane to the right",
        category::NAVIGATION,
    ),
    app(
        "workspace.cycle_layout_preset",
        "Cycle layout preset",
        category::VIEW,
    ),
    app(
        "workspace.toggle_zen_mode",
        "Toggle zen mode",
        category::VIEW,
    ),
    app(
        "workspace.open_in_window",
        "Open in new window",
        category::VIEW,
    ),
    app(
        "workspace.back_to_workspace",
        "Back to workspace",
        category::NAVIGATION,
    ),
    app(
        "workspace.cycle_display_density",
        "Cycle display density",
        category::VIEW,
    ),
    app("workspace.rename", "Rename workspace…", category::WORKSPACE),
    app(
        "workspace.open_bots",
        "Open bots",
        category::BOTS_AND_WEBHOOKS,
    ),
    app("workspace.leave", "Leave workspace…", category::WORKSPACE),
    app("workspace.open_agents", "Open Agents", category::AGENTS),
    app(
        "workspace.open_agent_sessions",
        "Open agent sessions",
        category::AGENTS,
    ),
    app(
        "workspace.open_agent_sessions_menu",
        "Open the agent sessions menu",
        category::AGENTS,
    ),
    app(
        "workspace.toggle_agent_session",
        "Switch between chat and agent session",
        category::AGENTS,
    ),
    app(
        "workspace.open_projects",
        "Open Projects",
        category::PROJECTS,
    ),
    app("workspace.new_project", "New project…", category::PROJECTS),
    app(
        "workspace.switch_project",
        "Switch project…",
        category::PROJECTS,
    ),
    app("workspace.open_unreads", "Open Unreads", category::UNREADS),
    app(
        "workspace.unreads_next",
        "Unreads: Next message",
        category::UNREADS,
    ),
    app(
        "workspace.unreads_previous",
        "Unreads: Previous message",
        category::UNREADS,
    ),
    app(
        "workspace.unreads_mark_group",
        "Unreads: Mark conversation as read",
        category::UNREADS,
    ),
    app(
        "workspace.unreads_open",
        "Unreads: Open message",
        category::UNREADS,
    ),
    app("workspace.unreads_undo", "Unreads: Undo", category::UNREADS),
    app("workspace.open_home", "Open Home", category::HOME),
    AppCommand {
        keybind_capable: false,
        ..app("workspace.edit_home", "Edit Home", category::HOME)
    },
    app(
        "workspace.open_audit_log",
        "Open Audit log",
        category::WORKSPACE,
    ),
    app(
        "workspace.open_message_requests",
        "Open message requests",
        category::PEOPLE,
    ),
    app(
        "workspace.toggle_pinned_messages",
        "Toggle pinned messages",
        category::CONVERSATIONS,
    ),
    app(
        "workspace.toggle_channel_bots",
        "Toggle bots in this channel",
        category::BOTS_AND_WEBHOOKS,
    ),
    app(
        "workspace.toggle_notifications",
        "Toggle notifications",
        category::NOTIFICATIONS,
    ),
    app(
        "workspace.toggle_conversation_members",
        "Toggle conversation members",
        category::CONVERSATIONS,
    ),
    app(
        "workspace.toggle_member_directory",
        "Toggle workspace members",
        category::WORKSPACE,
    ),
    app(
        "workspace.toggle_lens_picker",
        "Toggle channel lenses",
        category::CONVERSATIONS,
    ),
    app("workspace.go_back", "Go back", category::NAVIGATION),
    app("workspace.go_forward", "Go forward", category::NAVIGATION),
    app("app.quit", "Quit RIM", category::APP),
    app(
        "plugins.open_settings",
        "Open plugin settings",
        category::PLUGINS,
    ),
    app(
        "workspace.open_direct_messages",
        "Open direct messages",
        category::NAVIGATION,
    ),
    app("workspace.add", "Add a workspace…", category::WORKSPACE),
    app(
        "workspace.open_workspace_settings",
        "Open workspace settings",
        category::WORKSPACE,
    ),
    app(
        "workspace.open_join_requests",
        "Open join requests",
        category::WORKSPACE,
    ),
    app("people.set_status", "Set status…", category::PEOPLE),
    app("people.view_profile", "View profile…", category::PEOPLE),
    app("people.message", "Message someone…", category::PEOPLE),
    app("app.sign_out", "Sign out…", category::APP),
    app("app.check_for_updates", "Check for updates", category::APP),
    app("app.restart_to_update", "Restart to update", category::APP),
    app("app.open_log_folder", "Open log folder", category::APP),
    app("app.minimize_window", "Minimize window", category::APP),
    app(
        "app.toggle_maximize_window",
        "Maximize or restore window",
        category::APP,
    ),
    app("app.close_window", "Close window", category::APP),
    app("settings.open.profile", "Settings: Profile", category::APP),
    app(
        "settings.open.account",
        "Settings: Account & devices",
        category::APP,
    ),
    app(
        "settings.open.language",
        "Settings: Language & time",
        category::APP,
    ),
    app(
        "settings.open.plugin_dev",
        "Settings: Plugin development",
        category::APP,
    ),
    app(
        "settings.open.relay_identity",
        "Settings: Relay & identity",
        category::APP,
    ),
    app(
        "settings.open.security",
        "Settings: Security",
        category::APP,
    ),
    app("settings.open.desktop", "Settings: Desktop", category::APP),
    app(
        "settings.open.contacts",
        "Settings: Contacts",
        category::APP,
    ),
    app(
        "settings.open.messages",
        "Settings: Messages",
        category::APP,
    ),
    app(
        "settings.open.direct_messages",
        "Settings: Direct messages",
        category::APP,
    ),
    app(
        "settings.open.notifications",
        "Settings: Notifications",
        category::APP,
    ),
    app("settings.open.history", "Settings: History", category::APP),
    app(
        "settings.open.keybinds",
        "Settings: Keybinds",
        category::APP,
    ),
    app(
        "settings.open.keyboard",
        "Settings: Keyboard & shortcuts",
        category::APP,
    ),
    app(
        "settings.open.commands",
        "Settings: Commands",
        category::APP,
    ),
    app("settings.open.macros", "Settings: Macros", category::APP),
    app(
        "settings.open.pipelines",
        "Settings: Pipelines",
        category::APP,
    ),
    app("settings.open.plugins", "Settings: Plugins", category::APP),
    app(
        "settings.open.plugin_ai",
        "Settings: Assistant's plugin commands",
        category::APP,
    ),
    app("settings.open.state", "Settings: State", category::APP),
    app("settings.open.emoji", "Settings: Emoji", category::APP),
    app("settings.open.agents", "Settings: Agents", category::APP),
    app("settings.open.agent", "Settings: Assistant", category::APP),
    app(
        "settings.open.workspace",
        "Settings: Workspace",
        category::WORKSPACE,
    ),
    app(
        "settings.open.workspace_moderation",
        "Settings: Moderation",
        category::WORKSPACE,
    ),
    app(
        "settings.open.bots",
        "Settings: Bots & webhooks",
        category::WORKSPACE,
    ),
    app(
        "settings.open.moderation",
        "Settings: Instance moderation",
        category::APP,
    ),
    app("settings.open.about", "Settings: About", category::APP),
    app("settings.assign_keybind", "Assign keybind…", category::APP),
    app(
        "settings.back_up_history",
        "Back up history now",
        category::APP,
    ),
    app("app.run_macro", "Run macro…", category::APP),
    app(
        "app.toggle_pipeline",
        "Turn pipeline on or off…",
        category::APP,
    ),
    app("chat.start_reply", "Reply", category::MESSAGES),
    app("chat.start_edit", "Edit message", category::MESSAGES),
    app(
        "chat.forward_message",
        "Forward message…",
        category::MESSAGES,
    ),
    app(
        "chat.delete_attachment",
        "Delete attachment…",
        category::MESSAGES,
    ),
    app("chat.attach_file", "Attach file…", category::MESSAGES),
    app("chat.insert_emoji", "Insert emoji…", category::MESSAGES),
    app(
        "chat.select_next_message",
        "Select next message",
        category::MESSAGES,
    ),
    app(
        "chat.select_previous_message",
        "Select previous message",
        category::MESSAGES,
    ),
    app(
        "chat.select_first_message",
        "Select first message",
        category::MESSAGES,
    ),
    app(
        "chat.select_last_message",
        "Select last message",
        category::MESSAGES,
    ),
    app(
        "chat.toggle_fold",
        "Fold or unfold message",
        category::MESSAGES,
    ),
    app(
        "chat.open_invite",
        "Invite people…",
        category::CONVERSATIONS,
    ),
    app(
        "chat.browse_channels",
        "Browse channels…",
        category::CONVERSATIONS,
    ),
    app(
        "chat.accept_invitation",
        "Accept invitation",
        category::CONVERSATIONS,
    ),
    app(
        "chat.decline_invitation",
        "Decline invitation",
        category::CONVERSATIONS,
    ),
    app(
        "chat.mark_conversation_unread",
        "Mark conversation unread",
        category::CONVERSATIONS,
    ),
    app("chat.apply_lens", "Apply lens…", category::CONVERSATIONS),
    app("chat.clear_lens", "Clear lens", category::CONVERSATIONS),
    app(
        "notifications.mark_read",
        "Mark notification read",
        category::NOTIFICATIONS,
    ),
    app(
        "unreads.mark_all_shown",
        "Unreads: Mark all shown as read",
        category::UNREADS,
    ),
    app(
        "unreads.toggle_muted",
        "Unreads: Show or hide muted",
        category::UNREADS,
    ),
    app(
        "agents.allow_in_encrypted_conversation",
        "Let the Assistant read this conversation…",
        category::AGENTS,
    ),
    app(
        "moderation.open_reports",
        "Open reports",
        category::MODERATION,
    ),
    app(
        "moderation.resolve_report",
        "Resolve report…",
        category::MODERATION,
    ),
    app(
        "moderation.dismiss_report",
        "Dismiss report…",
        category::MODERATION,
    ),
    app("moderation.clear_flag", "Clear flag", category::MODERATION),
    app(
        "moderation.block_principal",
        "Block account…",
        category::MODERATION,
    ),
    app(
        "moderation.unblock_principal",
        "Unblock account…",
        category::MODERATION,
    ),
    app(
        "moderation.unblock_ip",
        "Unblock address…",
        category::MODERATION,
    ),
    app(
        "moderation.clear_profile",
        "Clear profile…",
        category::MODERATION,
    ),
    app(
        "workspace.revoke_invite",
        "Revoke invite…",
        category::WORKSPACE,
    ),
    app(
        "workspace.accept_join_request",
        "Accept join request…",
        category::WORKSPACE,
    ),
    app(
        "workspace.decline_join_request",
        "Decline join request…",
        category::WORKSPACE,
    ),
    app("bots.new", "New bot…", category::BOTS_AND_WEBHOOKS),
    app("bots.edit", "Edit bot…", category::BOTS_AND_WEBHOOKS),
    app(
        "bots.deactivate",
        "Deactivate bot…",
        category::BOTS_AND_WEBHOOKS,
    ),
    app(
        "bots.new_webhook",
        "New webhook…",
        category::BOTS_AND_WEBHOOKS,
    ),
    app(
        "bots.revoke_webhook",
        "Revoke webhook…",
        category::BOTS_AND_WEBHOOKS,
    ),
    app("plugins.install", "Install plugin…", category::PLUGINS),
    app(
        "plugins.toggle",
        "Turn plugin on or off…",
        category::PLUGINS,
    ),
    app("plugins.update", "Update plugin…", category::PLUGINS),
    app("plugins.uninstall", "Uninstall plugin…", category::PLUGINS),
    app(
        "plugins.revoke_ai_access",
        "Revoke a plugin's AI access…",
        category::PLUGINS,
    ),
    app("people.add_contact", "Add to contacts", category::PEOPLE),
    app(
        "people.remove_contact",
        "Remove from contacts",
        category::PEOPLE,
    ),
    app("people.block", "Block…", category::PEOPLE),
    app("people.unblock", "Unblock…", category::PEOPLE),
    app(
        "people.accept_request",
        "Accept message request",
        category::PEOPLE,
    ),
    app(
        "people.ignore_request",
        "Ignore message request",
        category::PEOPLE,
    ),
    app(
        "people.report_request",
        "Report message request…",
        category::PEOPLE,
    ),
    app(
        "people.read_request_first",
        "Read message request first",
        category::PEOPLE,
    ),
    app(
        "agents.approve_request",
        "Approve the agent's request…",
        category::AGENTS,
    ),
    app(
        "agents.refuse_request",
        "Refuse the agent's request",
        category::AGENTS,
    ),
    app(
        "agents.approve_pairing",
        "Connect the waiting agent…",
        category::AGENTS,
    ),
    app(
        "agents.refuse_pairing",
        "Don't connect the waiting agent",
        category::AGENTS,
    ),
    app("agents.disconnect", "Disconnect agent…", category::AGENTS),
    app(
        "agents.choose_reads",
        "Choose what an agent can read…",
        category::AGENTS,
    ),
    app(
        "agents.choose_plugin_commands",
        "Choose an agent's commands…",
        category::AGENTS,
    ),
    app("agents.open_runs", "Open agent runs", category::AGENTS),
    app(
        "agents.connect_agent",
        "Connect an agent…",
        category::AGENTS,
    ),
    app(
        "agents.start_session",
        "Start agent session…",
        category::AGENTS,
    ),
    app(
        "agents.stop_session",
        "Stop agent session",
        category::AGENTS,
    ),
    app(
        "agents.cancel_turn",
        "Cancel the agent's turn",
        category::AGENTS,
    ),
    app(
        "agents.toggle_background",
        "Show or hide background commands",
        category::AGENTS,
    ),
    app(
        "agents.stop_background_command",
        "Stop background command…",
        category::AGENTS,
    ),
    app(
        "agents.ask_about_message",
        "Ask agent about message…",
        category::AGENTS,
    ),
    app(
        "agents.ask_about_conversation",
        "Ask agent about conversation…",
        category::AGENTS,
    ),
    app(
        "agents.open_record",
        "What agents were given",
        category::AGENTS,
    ),
    app(
        "agents.clear_record",
        "Clear the agents record…",
        category::AGENTS,
    ),
    app(
        "agents.brief_project",
        "Brief me on this project…",
        category::AGENTS,
    ),
    app(
        "agents.wrap_up_project",
        "Wrap up this session…",
        category::AGENTS,
    ),
    app(
        "agents.new_cloud_task",
        "New cloud agent task…",
        category::AGENTS,
    ),
    app(
        "agents.send_conversation_to_cloud",
        "Send channel to a cloud agent…",
        category::AGENTS,
    ),
    app(
        "agents.send_message_to_cloud",
        "Send message to a cloud agent…",
        category::AGENTS,
    ),
    app(
        "agents.rename_session",
        "Rename agent session…",
        category::AGENTS,
    ),
    app(
        "agents.start_lead_session",
        "Start a team lead…",
        category::AGENTS,
    ),
    app("agents.stop_team", "Stop an agent team…", category::AGENTS),
    app("plugins.discover", "Discover plugins", category::PLUGINS),
];

impl AppCommand {
    /// The definition keybind validation checks this app command with: client-run, `Safe`,
    /// never AI-callable and in no list the server serves.
    pub(crate) fn definition(&self) -> CommandDefinitionDto {
        CommandDefinitionDto {
            id: self.id.to_string(),
            title: self.title.to_string(),
            description: String::new(),
            category: self.category.to_string(),
            source_kind: CommandSourceKindDto::BuiltIn,
            execution_target: CommandExecutionTargetDto::DesktopLocal,
            arguments: vec![],
            required_context: vec![],
            required_capabilities: vec![],
            visible_in_palette: false,
            visible_in_context_menus: false,
            keybind_capable: self.keybind_capable,
            dangerous: false,
            user_command_id: None,
            nl_description: None,
            intent_samples: vec![],
            ai_callable: false,
            sensitivity: CommandSensitivityDto::Safe,
            typed_verb: TypedVerb::Other,
            rate_limit_per_minute: None,
        }
    }
}

/// The app commands that approve, refuse, connect, start or manage an outside agent: no macro
/// step and no plugin runs one.
pub(crate) const AGENT_MANAGEMENT_COMMANDS: &[&str] = &[
    "agents.approve_request",
    "agents.refuse_request",
    "agents.approve_pairing",
    "agents.refuse_pairing",
    "agents.disconnect",
    "agents.choose_reads",
    "agents.choose_plugin_commands",
    "agents.open_runs",
    "agents.open_record",
    "agents.clear_record",
    "agents.connect_agent",
    "agents.start_session",
    "agents.stop_session",
    "agents.cancel_turn",
    "agents.toggle_background",
    "agents.stop_background_command",
    "agents.ask_about_message",
    "agents.ask_about_conversation",
    "agents.brief_project",
    "agents.wrap_up_project",
    "agents.start_lead_session",
    "agents.stop_team",
    "workspace.open_agent_sessions",
    "workspace.open_agent_sessions_menu",
    "workspace.toggle_agent_session",
];

/// Whether `command_id` is one of [`AGENT_MANAGEMENT_COMMANDS`].
pub(crate) fn is_agent_management_command(command_id: &str) -> bool {
    AGENT_MANAGEMENT_COMMANDS.contains(&command_id)
}

/// The definition of the app command `command_id`, or `None` when it names none.
pub(crate) fn app_command(command_id: &str) -> Option<CommandDefinitionDto> {
    APP_COMMANDS
        .iter()
        .find(|command| command.id == command_id)
        .map(AppCommand::definition)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::registry::{builtin_commands, collect_ai_callable_inventory};

    /// The reserved ids of the app commands that approve or refuse an outside agent's request
    /// or pairing.
    const AGENT_APPROVAL_IDS: [&str; 4] = [
        "agents.approve_request",
        "agents.refuse_request",
        "agents.approve_pairing",
        "agents.refuse_pairing",
    ];

    #[test]
    fn app_commands_and_builtins_share_no_id() {
        let builtins = builtin_commands();
        for command in APP_COMMANDS {
            assert!(
                builtins.iter().all(|builtin| builtin.id != command.id),
                "{} is both an app command and a builtin",
                command.id
            );
        }
    }

    #[test]
    fn app_command_ids_are_unique_and_categorised() {
        let mut ids: Vec<&str> = APP_COMMANDS.iter().map(|command| command.id).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "duplicate app command id");
        for command in APP_COMMANDS {
            assert!(
                category::ALL.contains(&command.category),
                "{}: {}",
                command.id,
                command.category
            );
        }
    }

    #[test]
    fn app_command_definitions_are_never_ai_callable() {
        for command in APP_COMMANDS {
            let definition = command.definition();
            assert!(!definition.ai_callable, "{}", command.id);
            assert_eq!(definition.sensitivity, CommandSensitivityDto::Safe);
        }
        assert!(app_command("workspace.open_home").is_some_and(|c| c.keybind_capable));
        assert!(app_command("workspace.edit_home").is_some_and(|c| !c.keybind_capable));
        assert!(app_command("chat.post_message").is_none());
    }

    /// Each settings tab command's id is `settings.open.` and a key of lowercase letters, digits
    /// and single underscores, and its title starts with `Settings: `.
    #[test]
    fn settings_tab_commands_follow_the_naming_rule() {
        let tabs: Vec<&AppCommand> = APP_COMMANDS
            .iter()
            .filter(|command| command.id.starts_with("settings.open."))
            .collect();
        assert_eq!(tabs.len(), 28);
        for command in tabs {
            let key = &command.id["settings.open.".len()..];
            assert!(
                !key.is_empty()
                    && !key.starts_with('_')
                    && !key.ends_with('_')
                    && !key.contains("__")
                    && key
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{}",
                command.id
            );
            assert!(command.title.starts_with("Settings: "), "{}", command.id);
            assert!(
                [category::APP, category::WORKSPACE].contains(&command.category),
                "{}",
                command.id
            );
        }
    }

    /// Every agent-management id is an app command in category Agents.
    #[test]
    fn agent_management_commands_are_app_commands() {
        assert_eq!(AGENT_MANAGEMENT_COMMANDS.len(), 25);
        for id in AGENT_MANAGEMENT_COMMANDS {
            let definition = app_command(id).unwrap_or_else(|| panic!("{id} is an app command"));
            assert_eq!(definition.category, category::AGENTS, "{id}");
        }
        for id in AGENT_APPROVAL_IDS {
            assert!(is_agent_management_command(id), "{id}");
        }
        assert!(!is_agent_management_command(
            "agents.allow_in_encrypted_conversation"
        ));
    }

    /// The approval ids are app commands in category Agents: never a builtin the server lists,
    /// never AI-callable, and run only by the client.
    #[test]
    fn agent_approval_commands_are_offered_to_no_agent() {
        let builtins = builtin_commands();
        let ai_callable = collect_ai_callable_inventory(&builtins);
        for id in AGENT_APPROVAL_IDS {
            assert!(!ai_callable.contains(&id), "{id}");
            assert!(builtins.iter().all(|builtin| builtin.id != id), "{id}");
            let definition = app_command(id).unwrap_or_else(|| panic!("{id} is an app command"));
            assert!(!definition.ai_callable, "{id}");
            assert!(!definition.visible_in_palette, "{id}");
            assert_eq!(
                definition.execution_target,
                CommandExecutionTargetDto::DesktopLocal,
                "{id}"
            );
            assert_eq!(definition.category, category::AGENTS, "{id}");
        }
    }

    /// The checked-in list of app command ids names exactly the ids of [`APP_COMMANDS`], sorted.
    #[test]
    fn app_command_ids_match_the_checked_in_list() {
        let listed: Vec<&str> = include_str!("../../../../docs/app-command-ids.txt")
            .lines()
            .collect();
        let mut sorted = listed.clone();
        sorted.sort_unstable();
        assert_eq!(listed, sorted, "docs/app-command-ids.txt is not sorted");
        let mut ids: Vec<&str> = APP_COMMANDS.iter().map(|command| command.id).collect();
        ids.sort_unstable();
        assert_eq!(
            ids, listed,
            "docs/app-command-ids.txt differs from APP_COMMANDS"
        );
    }
}
