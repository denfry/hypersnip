// Use the PipeWire remote opened for the monitor the person agreed to share, only for this recording.
function record() {
    const { Gst } = imports.gi;
    Gst.init(null);
    const iface = 'org.freedesktop.portal.ScreenCast';
    const window = ARGV[0] === 'window';
    const recording = !window || ARGV[1] === 'record';
    let [x, y, w, h, left, top, width, height, monitors] = ARGV.map(Number);
    const session = openSession(iface);
    let pipeline;
    try {
        const options = { types: new GLib.Variant('u', window ? 2 : 1) };
        if (recording) {
            try {
                const [modes] = bus.call_sync(dest, root, 'org.freedesktop.DBus.Properties', 'Get',
                    new GLib.Variant('(ss)', [iface, 'AvailableCursorModes']), null, Gio.DBusCallFlags.NONE, 1500, null).deepUnpack();
                if (modes.unpack() & 2) options.cursor_mode = new GLib.Variant('u', 2);
            } catch (_) {}
        }
        request(iface, 'SelectSources', '(oa{sv})', [session], options);
        const sources = request(iface, 'Start', '(osa{sv})', [session, '']).streams.deepUnpack();
        if (sources.length !== 1) throw new Error('Choose one monitor');
        const [node, props] = sources[0];
        const position = props.position?.deepUnpack();
        if (monitors > 1 && (!position || x !== position[0] || y !== position[1])) {
            throw new Error('The selected region is on a different monitor');
        }
        const [reply, fds] = bus.call_with_unix_fd_list_sync(dest, root, iface, 'OpenPipeWireRemote',
            new GLib.Variant('(oa{sv})', [session, {}]), null, Gio.DBusCallFlags.NONE, 4000, null, null);
        const fd = fds.get(reply.deepUnpack()[0]);
        const target = props['pipewire-serial'] ? 'target-object=' + props['pipewire-serial'].unpack() : 'path=' + node;
        // Fix the input pixel aspect too. With a range here PipeWire 1.2 can wait for a format after the stream has started.
        const crop = window ? ' ! video/x-raw,format=BGRA' :
            ' ! videoscale ! video/x-raw,format=BGRA,pixel-aspect-ratio=1/1,width=' + w + ',height=' + h +
            ' ! videocrop left=' + left + ' top=' + top + ' right=' + (w - left - width) + ' bottom=' + (h - top - height);
        pipeline = Gst.parse_launch('pipewiresrc fd=' + fd + ' ' + target +
            ' always-copy=true ! video/x-raw,pixel-aspect-ratio=1/1 ! videoconvert' + crop +
            ' ! appsink name=region max-buffers=1 drop=true sync=false');
        const sink = pipeline.get_by_name('region');
        pipeline.set_state(Gst.State.PLAYING);
        const out = output();
        const Input = unix ? unix.InputStream : Gio.UnixInputStream;
        const input = new Input({fd: 0, close_fd: false});
        function sample(wait) {
            const frame = sink.emit('try-pull-sample', wait);
            if (frame) {
                const caps = frame.get_caps().get_structure(0);
                const fw = caps.get_int('width')[1];
                const fh = caps.get_int('height')[1];
                if (window && !width) { width = fw; height = fh; }
                if (!width || !height || fw !== width || fh !== height) throw new Error('The stream size changed');
                const buffer = frame.get_buffer();
                if (buffer.get_size() !== width * height * 4) throw new Error('The stream size changed');
                return buffer.extract_dup(0, buffer.get_size());
            }
            if (pipeline.get_bus().pop_filtered(Gst.MessageType.ERROR | Gst.MessageType.EOS)) {
                throw new Error('The desktop ended the recording');
            }
            return null;
        }
        let last = sample(5000000000);
        if (!last) throw new Error('No frame arrived');
        // Start the GIF clock only once the choice is made. A static desktop may not send another frame.
        const header = new DataView(new ArrayBuffer(8));
        header.setUint32(0, width, true);
        header.setUint32(4, height, true);
        out.write_all(new Uint8Array(header.buffer), null);
        const loop = new GLib.MainLoop(null, false);
        let failure;
        bus.signal_subscribe(dest, 'org.freedesktop.portal.Session', 'Closed', session, null,
            Gio.DBusSignalFlags.NONE, () => loop.quit());
        const channel = GLib.IOChannel.unix_new(0);
        GLib.io_add_watch(channel, GLib.PRIORITY_DEFAULT, GLib.IOCondition.IN | GLib.IOCondition.HUP | GLib.IOCondition.ERR,
            (_source, state) => {
                if (state & GLib.IOCondition.IN) {
                    try {
                        if (input.read_bytes(1, null).get_size()) {
                            last = sample(8000000) || last;
                            out.write_all(last, null);
                            return GLib.SOURCE_CONTINUE;
                        }
                    } catch (e) { failure = e; }
                }
                loop.quit();
                return GLib.SOURCE_REMOVE;
            });
        loop.run();
        if (failure) throw failure;
    } finally {
        if (pipeline) pipeline.set_state(Gst.State.NULL);
        closeSession(session);
    }
}

try { record(); } catch (e) { printerr(e.message); imports.system.exit(1); }
