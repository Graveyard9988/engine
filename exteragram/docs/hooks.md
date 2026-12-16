# hooks

реєстр правок host, які робить накладка. генерується, руками не правити:

```powershell
cargo run --locked --manifest-path engine/Cargo.toml -- extera apply --map > engine/exteragram/docs/hooks.md
```

регенеруй після кожної зміни `manifest/edits-*.json`. `net lines` рахує різницю рядків `after` мінус `before`.

| area | file | hunks | net lines |
| --- | --- | --- | --- |
| fork | `src/fork/InuHooks.kt` | 2 | +4 |
| fork | `src/fork/helpers/SafeModeHelper.kt` | 1 | +1 |
| fork | `src/fork/helpers/chat/ChatActionsHelper.kt` | 2 | +2 |
| fork | `src/fork/helpers/chat/ChatHelper.kt` | 3 | +4 |
| fork | `src/fork/helpers/dialogs/DrawerDialogsMenu.kt` | 1 | +1 |
| fork | `src/fork/helpers/plugins/PluginManager.kt` | 3 | +3 |
| fork | `src/fork/helpers/profile/ProfileHelper.kt` | 2 | +2 |
| fork | `src/fork/ui/settings/PluginInfoActivity.kt` | 4 | +12 |
| fork | `src/fork/ui/settings/PluginInstallSheet.kt` | 11 | +57 |
| fork | `src/fork/ui/settings/PluginsActivity.kt` | 8 | +67 |
| gradle | `worktree/TMessagesProj_App/build.gradle` | 4 | +26 |
| gradle | `worktree/build.gradle` | 1 | +1 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/messenger/AndroidUtilities.java` | 4 | +4 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/messenger/MessagesController.java` | 2 | +42 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/messenger/MessagesStorage.java` | 1 | +3 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/messenger/NotificationCenter.java` | 1 | +5 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/messenger/SendMessagesHelper.java` | 1 | +14 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/messenger/browser/Browser.java` | 1 | +11 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/tgnet/ConnectionsManager.java` | 2 | +35 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/ui/ChatActivity.java` | 2 | +6 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/ui/Components/SearchDownloadsContainer.java` | 1 | +3 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/ui/Components/SharedMediaLayout.java` | 1 | +3 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/ui/Components/UItem.java` | 3 | +40 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/ui/FilteredSearchView.java` | 1 | +3 |
| stock | `worktree/TMessagesProj/src/main/java/org/telegram/ui/LaunchActivity.java` | 5 | +19 |
