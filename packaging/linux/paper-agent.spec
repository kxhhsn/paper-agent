# The package for Fedora, openSUSE and their relatives. scripts/package_linux.sh
# puts the files together, so there is nothing to build here.
Name:           paper-agent
Version:        %{app_version}
Release:        1
Summary:        Dashboard and voice assistant for e-paper displays
License:        GPL-3.0-only
URL:            https://github.com/kxhhsn/paper-agent
# Found while the program runs. Without them it works in the browser.
Recommends:     (libwebkitgtk-6.0.so.4()(64bit) or libwebkit2gtk-4.1.so.0()(64bit))
Recommends:     (google-noto-sans-cjk-fonts or google-noto-sans-cjk-vf-fonts or google-noto-sans-sc-fonts)
Recommends:     polkit
Recommends:     xdg-utils
Suggests:       bluez

%description
Shows weather, quotes and music on an M5Stack PaperS3, a ZECTRIX NOTE4 or any
device with a web browser, and answers questions spoken into a Bluetooth voice
remote. Includes the control page, a tray symbol and firmware installation over
USB.

%install
cp -a %{app_files}/. %{buildroot}/

%files
/usr/bin/paper-agent
/usr/share/applications/paper-agent.desktop
/usr/share/icons/hicolor/scalable/apps/paper-agent.svg
/usr/share/icons/hicolor/256x256/apps/paper-agent.png
%doc /usr/share/doc/paper-agent
