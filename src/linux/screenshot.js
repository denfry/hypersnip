// A non-interactive GNOME capture can leave an uncropped PNG in Pictures. Never remove an earlier or edited file.
function temporaryCapture(file, since) {
    const folder = file.get_parent()?.get_path();
    const pictures = GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_PICTURES);
    if (!folder || (folder !== GLib.get_home_dir() && folder !== pictures)) return null;
    if (!/^Screenshot(-[0-9]+)?\.png$/.test(file.get_basename())) return null;
    const info = file.query_info('standard::type,time::created,time::created-usec,unix::nlink,etag::value,id::file',
        Gio.FileQueryInfoFlags.NOFOLLOW_SYMLINKS, null);
    const born = info.get_attribute_uint64('time::created') * 1000000 + info.get_attribute_uint32('time::created-usec');
    if (born < since || info.get_file_type() !== Gio.FileType.REGULAR || info.get_attribute_uint32('unix::nlink') !== 1) return null;
    const id = info.get_attribute_string('id::file');
    return id && info.get_etag() ? id + ':' + info.get_etag() : null;
}

function screenshot(copy) {
    const start = GLib.get_real_time();
    const result = request('org.freedesktop.portal.Screenshot', 'Screenshot', '(sa{sv})', [''],
        { interactive: new GLib.Variant('b', false) });
    const uri = result.uri.unpack();
    if (!uri.startsWith('file:///')) throw new Error('No local image');
    const file = Gio.File.new_for_uri(uri);
    let own;
    try { own = temporaryCapture(file, start); } catch (_) {}
    try {
        if (copy) output().splice(file.read(null), Gio.OutputStreamSpliceFlags.CLOSE_SOURCE, null);
    } finally {
        if (own) {
            try { if (own === temporaryCapture(file, start)) file.delete(null); } catch (_) {}
        }
    }
}

// GNOME asks a named application for screen access only when a window of that application is focused.
// Offer this once, before the overlay exists. Never activate a window over the application being captured.
function firstUse() {
    imports.gi.versions.Gtk = '4.0';
    const { Gtk } = imports.gi;
    GLib.set_prgname(appId);
    const app = new Gtk.Application({application_id: appId, flags: Gio.ApplicationFlags.NON_UNIQUE});
    app.register(null);
    const window = new Gtk.ApplicationWindow({application: app, title: 'HyperSnip', resizable: false});
    const box = new Gtk.Box({orientation: Gtk.Orientation.VERTICAL, spacing: 20,
        margin_top: 24, margin_bottom: 24, margin_start: 32, margin_end: 32});
    box.append(new Gtk.Image({icon_name: 'applets-screenshooter-symbolic', pixel_size: 38}));
    box.append(new Gtk.Label({label: ARGV[1], max_width_chars: 45, wrap: true, justify: Gtk.Justification.CENTER}));
    const start = new Gtk.Button({label: ARGV[2], halign: Gtk.Align.CENTER});
    start.add_css_class('suggested-action');
    box.append(start);
    window.set_child(box);
    const loop = new GLib.MainLoop(null, false);
    let approved = false;
    window.connect('close-request', () => { loop.quit(); return true; });
    start.connect('clicked', () => {
        start.set_sensitive(false);
        try {
            screenshot(false);
            approved = true;
        } catch (_) {
            approved = false;
        } finally { loop.quit(); }
    });
    const timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 90000, () => { loop.quit(); return GLib.SOURCE_CONTINUE; });
    window.set_visible(true);
    loop.run();
    GLib.source_remove(timer);
    window.destroy();
    if (!approved) return false;
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 350, () => { loop.quit(); return GLib.SOURCE_REMOVE; });
    loop.run();
    return true;
}

try {
    const setup = registered && ARGV[0] && (GLib.getenv('XDG_CURRENT_DESKTOP') || '').toLowerCase().split(':').includes('gnome');
    const marker = setup ? Gio.File.new_for_path(ARGV[0]) : null;
    const initial = marker && !marker.query_exists(null);
    if (initial && !firstUse()) imports.system.exit(2);
    screenshot(true);
    if (initial) {
        try {
            GLib.mkdir_with_parents(marker.get_parent().get_path(), 0o700);
            marker.create(Gio.FileCreateFlags.PRIVATE, null).close(null);
        } catch (_) {}
    }
} catch (e) { printerr(e.message); imports.system.exit(1); }
