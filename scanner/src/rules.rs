//! Capability taxonomy. Names are intentionally scoped where SDK identity is known.
pub(crate) fn prefix(p: &str, x: &str) -> bool {
    p == x || p.strip_prefix(x).is_some_and(|t| t.starts_with('.'))
}

pub(crate) fn last(p: &str) -> &str {
    p.rsplit('.').next().unwrap_or(p)
}

fn network_non_transport(p: &str) -> bool {
    [
        "requests.structures",
        "requests.exceptions",
        "requests.status_codes",
        "urllib3.exceptions",
        "urllib3.util",
    ]
    .iter()
    .any(|x| prefix(p, x))
        || matches!(
            p,
            "requests.RequestException"
                | "requests.HTTPError"
                | "requests.ConnectionError"
                | "requests.Timeout"
                | "httpx.HTTPError"
                | "httpx.TimeoutException"
                | "httpx.RequestError"
                | "httpx.HTTPStatusError"
                | "httpx.Headers"
                | "httpx.URL"
                | "httpx.Timeout"
                | "httpx.Limits"
                | "aiohttp.ClientError"
                | "aiohttp.ClientResponseError"
                | "aiohttp.ClientTimeout"
                | "http.client.HTTPException"
                | "http.client.IncompleteRead"
                | "http.client.RemoteDisconnected"
                | "socket.error"
                | "socket.gaierror"
                | "socket.herror"
                | "socket.timeout"
        )
}

pub(crate) fn network(p: &str) -> bool {
    if network_non_transport(p) {
        return false;
    }
    [
        "requests",
        "httpx",
        "urllib.request",
        "urllib3",
        "aiohttp",
        "socket",
        "http.client",
        "websocket",
    ]
    .iter()
    .any(|x| prefix(p, x))
        || [
            "fetch",
            "globalThis.fetch",
            "inu.fetch",
            "XMLHttpRequest",
            "WebSocket",
            "navigator.sendBeacon",
        ]
        .contains(&p)
}

pub(crate) fn execute(p: &str) -> bool {
    [
        "eval",
        "exec",
        "compile",
        "Function",
        "globalThis.eval",
        "globalThis.Function",
        "builtins.eval",
        "builtins.exec",
        "builtins.compile",
    ]
    .contains(&p)
}

pub(crate) fn decoder(p: &str) -> bool {
    [
        "base64.b64decode",
        "base64.urlsafe_b64decode",
        "base64.b32decode",
        "base64.b16decode",
        "base64.b85decode",
        "base64.a85decode",
        "binascii.unhexlify",
        "binascii.a2b_base64",
        "atob",
        "globalThis.atob",
        "Buffer.from",
        "zlib.decompress",
        "gzip.decompress",
        "lzma.decompress",
        "bz2.decompress",
        "bytes.fromhex",
        "codecs.decode",
        "zipfile.ZipFile",
        "ZipFile",
        "tarfile.open",
        "decodeURIComponent",
        "decodeURI",
        "urllib.parse.unquote",
        "urllib.parse.unquote_plus",
    ]
    .contains(&p)
}

pub(crate) fn taint_pass_through(p: &str) -> bool {
    decoder(p)
        || [
            "json.dumps",
            "json.loads",
            "JSON.stringify",
            "JSON.parse",
            "io.BytesIO",
            "BytesIO",
            "str",
            "bytes",
            "bytearray",
            "encodeURIComponent",
            "urllib.request.Request",
            "requests.Request",
            "httpx.Request",
        ]
        .contains(&p)
}

pub(crate) fn process(p: &str) -> bool {
    if matches!(
        p,
        "subprocess.SubprocessError"
            | "subprocess.CalledProcessError"
            | "subprocess.TimeoutExpired"
            | "subprocess.PIPE"
            | "subprocess.STDOUT"
            | "subprocess.DEVNULL"
    ) {
        return false;
    }
    prefix(p, "subprocess")
        || [
            "os.system",
            "os.popen",
            "os.execl",
            "os.execle",
            "os.execlp",
            "os.execlpe",
            "os.execv",
            "os.execve",
            "os.execvp",
            "os.execvpe",
            "os.spawnl",
            "os.spawnle",
            "os.spawnlp",
            "os.spawnlpe",
            "os.spawnv",
            "os.spawnve",
            "os.spawnvp",
            "os.spawnvpe",
            "os.posix_spawn",
            "os.posix_spawnp",
            "asyncio.create_subprocess_exec",
            "asyncio.create_subprocess_shell",
            "pty.spawn",
            "java.lang.Runtime.exec",
            "Runtime.exec",
            "ProcessBuilder",
            "java.lang.ProcessBuilder",
        ]
        .contains(&p)
}

pub(crate) fn secret_path(p: &str) -> bool {
    let p = p.to_ascii_lowercase().replace('\\', "/");
    p.contains("/tgnet/")
        || p.ends_with("/tgnet")
        || p.ends_with("tgnet.dat")
        || p.ends_with("tgnet.dat.bak")
        || p.ends_with("tgnet.dat.tmp")
        || p.ends_with("userconfing.xml")
        || p.ends_with("userconfig.xml")
        || p.ends_with("cache4.db")
        || p.ends_with("cache4.db-wal")
        || p.ends_with("cache4.db-shm")
        || p.ends_with(".session")
        || p.contains("/tdata/")
}

pub(crate) fn plugin_file_path(p: &str) -> bool {
    let p = p.to_ascii_lowercase();
    p.ends_with(".plugin") || p.ends_with(".inu.js")
}

pub(crate) fn sensitive_source(p: &str) -> bool {
    [
        "inu.clipboard.read",
        "inu.clipboard.getText",
        "navigator.clipboard.readText",
        "inu.account.getMessages",
        "inu.account.getMessagesCached",
        "inu.account.getDialogsCached",
        "inu.account.getDraft",
        "inu.account.getPeer",
        "inu.account.getHistory",
        "inu.account.iterHistory",
        "inu.account.getDialogs",
        "inu.account.iterDialogs",
        "inu.account.previewMessage",
        "inu.account.downloadMediaToFile",
        "inu.account.downloadMedia",
        "ClipboardManager.getPrimaryClip",
        "ClipboardManager.getText",
        "android_utils.get_clipboard",
        "MessagesStorage.getMessages",
        "MessagesStorage.getMessagesInternal",
        "MessagesStorage.getDialogs",
        "MessagesController.getMessages",
        "MessagesController.getDialogs",
        "ContactsController.getContacts",
        "ConnectionsManager.getAuthKey",
        "UserConfig.getCurrentUser",
        "UserConfig.getClientPhone",
        "StringSession.save",
    ]
    .iter()
    .any(|x| p == *x || p.ends_with(&format!(".{x}")))
}

pub(crate) fn is_open(p: &str) -> bool {
    ["open", "io.open", "builtins.open"].contains(&p)
}

pub(crate) fn rpc_sensitive(p: &str) -> bool {
    matches!(
        p,
        "messages.getHistory"
            | "messages.getMessages"
            | "channels.getMessages"
            | "messages.getDialogs"
            | "contacts.getContacts"
            | "contacts.search"
            | "messages.search"
            | "messages.searchGlobal"
            | "account.getAuthorizations"
            | "auth.exportAuthorization"
    )
}

pub(crate) fn rpc_call(p: &str) -> bool {
    matches!(
        p,
        "inu.account.invoke"
            | "inu.invokeRpc"
            | "inu.account.invokeRpc"
            | "client_utils.send_request"
            | "ConnectionsManager.sendRequest"
    ) || p.ends_with(".ConnectionsManager.sendRequest")
}

pub(crate) fn rpc_user_action(p: &str) -> bool {
    matches!(
        p,
        "messages.sendMessage"
            | "messages.forwardMessages"
            | "channels.joinChannel"
            | "messages.importChatInvite"
            | "account.updateProfile"
            | "account.updateUsername"
            | "contacts.deleteContacts"
    )
}

// Based on the SDK takeoverMethods catalogue. getPassword is additionally
// inventoried as account-sensitive, but is not claimed to be a filtered method.
pub(crate) fn rpc_takeover(p: &str) -> bool {
    p.starts_with("auth.")
        || matches!(
            p,
            "account.getPasskeys"
                | "account.deletePasskey"
                | "account.registerPasskey"
                | "account.initPasskeyRegistration"
                | "account.registerDevice"
                | "account.unregisterDevice"
                | "account.deleteAccount"
                | "account.changePhone"
                | "account.getAuthorizations"
                | "account.resetAuthorization"
                | "account.acceptAuthorization"
                | "account.verifyPhone"
                | "account.verifyEmail"
                | "account.resetPassword"
                | "account.updatePasswordSettings"
                | "messages.requestUrlAuth"
                | "messages.acceptUrlAuth"
        )
}

pub(crate) fn rpc_account_security(p: &str) -> bool {
    rpc_takeover(p) || p == "account.getPassword"
}

pub(crate) fn account_action(p: &str) -> bool {
    matches!(
        p,
        "inu.account.sendMessage"
            | "inu.account.forwardMessages"
            | "inu.account.sendMedia"
            | "inu.account.sendMultiMedia"
            | "inu.account.editMessage"
            | "inu.account.deleteMessages"
            | "inu.account.setReaction"
            | "inu.account.readHistory"
            | "inu.account.sendTyping"
            | "inu.account.setDraft"
            | "client_utils.send_message"
            | "client_utils.edit_message"
            | "SendMessagesHelper.sendMessage"
    ) || p.ends_with(".SendMessagesHelper.sendMessage")
}

/// Account API method to the grant and scope its typings name in `@needs-grant`.
pub(crate) fn account_grant(p: &str) -> Option<(&'static str, Option<&'static str>)> {
    let (grant, scope) = match p.strip_prefix("inu.account.")? {
        "isPremium" | "getMe" => ("account.read", "self"),
        "getUser" | "getChat" | "getPeer" | "getUsers" | "getChats" | "getUserFull"
        | "getChatFull" | "getUserFullCached" | "getChatFullCached" | "resolvePeer"
        | "resolvePeerCached" | "resolveUser" | "resolveChannel" | "resolvePeerMany" => {
            ("account.read", "peers")
        }
        "getDialog" | "isDialogMuted" | "getTopicCached" | "getDialogs" | "iterDialogs"
        | "getDialogsCached" | "getChatFoldersCached" | "getTopics" | "iterTopics" => {
            ("account.read", "dialogs")
        }
        "previewMessage" | "getMessagesCached" | "getMessages" | "getMessageFile"
        | "downloadMedia" | "downloadMediaToFile" => ("account.read", "messages"),
        "getHistory" | "iterHistory" => ("account.read", "history"),
        "getDraft" => ("account.read", "draft"),
        "uploadFile" | "createLocalMedia" | "sendMessage" | "sendMedia" | "sendMultiMedia" => {
            ("account.write", "send")
        }
        "editMessage" => ("account.write", "edit"),
        "deleteMessages" => ("account.write", "delete"),
        "forwardMessages" => ("account.write", "forward"),
        "setReaction" => ("account.write", "react"),
        "readHistory" => ("account.write", "read"),
        "sendTyping" => ("account.write", "typing"),
        "setDraft" => ("account.write", "draft"),
        "suppressNotifications" => return Some(("notifications.suppress", None)),
        "initTakeoutSession" => return Some(("takeout", None)),
        _ => return None,
    };
    Some((grant, Some(scope)))
}

pub(crate) fn security_tamper_target(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "trustmanager",
        "x509trustmanager",
        "hostnameverifier",
        "certificatepinner",
        "sslcontext",
        "biometricprompt",
        "fingerprintcontroller",
        "passcodeactivity",
        "passcodehash",
        "pluginguard",
        "plugininstallsheet",
        "pluginscontroller",
        "pluginmanager",
        "pluginengine",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

pub(crate) fn encrypted_cipher_api(p: &str) -> bool {
    prefix(p, "Crypto.Cipher")
        || prefix(p, "cryptography.fernet")
        || matches!(
            p,
            "Cipher.getInstance"
                | "javax.crypto.Cipher.getInstance"
                | "crypto.subtle.decrypt"
                | "AES.new"
        )
}

// Argument index carrying the callback, followed by an optional Account parameter.
pub(crate) fn callback_shape(p: &str, argc: usize) -> Option<(usize, Option<usize>)> {
    match (p, argc) {
        ("inu.onNewMessage" | "inu.onMessageEdited", 1) => Some((0, Some(1))),
        ("inu.withCurrentAccount", 1) => Some((0, Some(0))),
        ("inu.onMessageDeleted", 1) => Some((0, Some(2))),
        ("inu.onUpdate" | "inu.filterMessages", 2) => Some((1, Some(1))),
        ("inu.interceptUpdate" | "inu.interceptRpc", 2..=3) => Some((1, None)),
        ("inu.interceptSendMessage", 1) => Some((0, None)),
        ("inu.interceptSendMessage", 2) => Some((1, None)),
        _ => None,
    }
}

// A capability namespace is not itself a transport sink (e.g. constructing a
// session or parsing a response). Keep the inventory broader than flow rules.
pub(crate) fn network_sink(p: &str) -> bool {
    if network_non_transport(p) {
        return false;
    }
    if matches!(
        p,
        "fetch"
            | "globalThis.fetch"
            | "inu.fetch"
            | "navigator.sendBeacon"
            | "urllib.request.urlopen"
            | "urllib.request.urlretrieve"
    ) {
        return true;
    }
    if [
        "requests",
        "httpx",
        "aiohttp",
        "http.client",
        "urllib.request",
        "urllib3",
        "socket",
        "websocket",
    ]
    .iter()
    .any(|x| prefix(p, x))
    {
        return matches!(
            last(p),
            "get"
                | "post"
                | "put"
                | "patch"
                | "delete"
                | "head"
                | "request"
                | "send"
                | "sendall"
                | "sendto"
                | "connect"
                | "urlopen"
                | "urlretrieve"
        );
    }
    false
}
