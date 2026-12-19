# Sourced by AppRun. A distro WebKit must use its matching helper processes,
# and GVfs modules must load against the distro's GIO.
export APPDIR="${APPDIR:-$(dirname "$(realpath "$0")")}"
system_lib=/usr/lib/x86_64-linux-gnu
webkit="$system_lib/webkit2gtk-4.1"
if [[ -f "$system_lib/libwebkit2gtk-4.1.so.0" &&
      -x "$webkit/WebKitWebProcess" && -x "$webkit/WebKitNetworkProcess" ]]; then
    # linuxdeploy sets DT_RUNPATH to the bundle. Prefer Ubuntu's desktop stack.
    export LD_LIBRARY_PATH="$system_lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
else
    # The bundled GIO cannot load modules built for a newer GLib.
    export GIO_MODULE_DIR="$APPDIR/usr/lib/gio/modules"
    unset GIO_EXTRA_MODULES
    source "$APPDIR/gtk-settings.sh"
    export WEBKIT_EXEC_PATH="$APPDIR$webkit"
    export WEBKIT_INJECTED_BUNDLE_PATH="$WEBKIT_EXEC_PATH/injected-bundle"
fi
