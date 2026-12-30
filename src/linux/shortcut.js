// The compositor decides which desktop shortcut may be used (#6357).
function holdShortcut() {
    const iface = 'org.freedesktop.portal.GlobalShortcuts';
    const loop = new GLib.MainLoop(null, false);
    const session = openSession(iface);
    try {
        bus.signal_subscribe(dest, iface, 'Activated', root, null, Gio.DBusSignalFlags.NONE,
            (_bus, _name, _path, _iface, _signal, params) => {
                const [handle, id] = params.deepUnpack();
                if (handle === session && id === 'snip') print('snip');
            });
        bus.signal_subscribe(dest, 'org.freedesktop.portal.Session', 'Closed', session, null,
            Gio.DBusSignalFlags.NONE, () => loop.quit());
        const actions = [['snip', { description: s(ARGV[1]), preferred_trigger: s(ARGV[0]) }]];
        let result = request(iface, 'BindShortcuts', '(oa(sa{sv})sa{sv})', [session, actions, '']);
        if (!result.shortcuts) result = request(iface, 'ListShortcuts', '(oa{sv})', [session]);
        if (!result.shortcuts.deepUnpack().some(([id]) => id === 'snip')) return;
        print('ready');
        const input = GLib.IOChannel.unix_new(0);
        GLib.io_add_watch(input, GLib.PRIORITY_DEFAULT, GLib.IOCondition.HUP | GLib.IOCondition.ERR, () => {
            loop.quit();
            return GLib.SOURCE_REMOVE;
        });
        loop.run();
    } finally {
        closeSession(session);
    }
}

try { holdShortcut(); } catch (_) { imports.system.exit(1); }
