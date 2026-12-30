// Each helper has its own bus connection. Only follow replies to requests on that connection (issue 6357).
const { Gio, GLib } = imports.gi;
const bus = Gio.DBus.session;
const dest = 'org.freedesktop.portal.Desktop';
const root = '/org/freedesktop/portal/desktop';
const token = () => 'hs' + GLib.random_int();
const s = text => new GLib.Variant('s', text);
const appId = 'io.github.gelenmedya.HyperSnip';
let unix;
try { unix = imports.gi.GioUnix; } catch (_) {}

function output() {
    const Stream = unix ? unix.OutputStream : Gio.UnixOutputStream;
    return new Stream({fd: 1, close_fd: false});
}

// A host program may identify itself before the first portal call. Older portals use their own identification.
let registered = false;
try {
    bus.call_sync(dest, root, 'org.freedesktop.host.portal.Registry', 'Register',
        new GLib.Variant('(sa{sv})', [appId, {}]), null, Gio.DBusCallFlags.NONE, 3000, null);
    registered = true;
} catch (_) {}

function request(iface, method, signature, args, options = {}) {
    const loop = new GLib.MainLoop(null, false);
    const id = token();
    const sender = bus.get_unique_name().slice(1).replaceAll('.', '_');
    let path = root + '/request/' + sender + '/' + id;
    let result;
    const subscription = bus.signal_subscribe(dest, 'org.freedesktop.portal.Request', 'Response', null, null,
        Gio.DBusSignalFlags.NONE, (_bus, _name, target, _iface, _signal, response) => {
            if (target !== path) return;
            const [status, values] = response.deepUnpack();
            if (status === 0) result = values;
            // GNOME 48 can report an error together with the binding. Ask the same session if it really has one.
            if (status === 2 && method === 'BindShortcuts' && values.shortcuts) result = {};
            loop.quit();
        });
    const timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 90000, () => {
        bus.call(dest, path, 'org.freedesktop.portal.Request', 'Close', null, null, Gio.DBusCallFlags.NONE, 1000, null, null);
        loop.quit();
        return GLib.SOURCE_CONTINUE;
    });
    try {
        args.push({ ...options, handle_token: s(id) });
        path = bus.call_sync(dest, root, iface, method, new GLib.Variant(signature, args),
            null, Gio.DBusCallFlags.NONE, 5000, null).deepUnpack()[0];
        loop.run();
        if (!result) throw new Error('Desktop request cancelled');
        return result;
    } finally {
        GLib.source_remove(timer);
        bus.signal_unsubscribe(subscription);
    }
}

function openSession(iface) {
    return request(iface, 'CreateSession', '(a{sv})', [], { session_handle_token: s(token()) }).session_handle.unpack();
}

function closeSession(session) {
    try {
        bus.call_sync(dest, session, 'org.freedesktop.portal.Session', 'Close', null, null, Gio.DBusCallFlags.NONE, 1500, null);
    } catch (_) {}
}
