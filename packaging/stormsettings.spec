# Made by deploy/build-rpm.sh, which gives VERSION, RELEASE, COMMIT and STAGE.
%global debug_package %{nil}
%global __os_install_post %{nil}
# rpmbuild asks for a loader that reads this table, which static programs have too.
%global __requires_exclude ^rtld\\(GNU_HASH\\)$
Name: stormsettings
Version: %{VERSION}
Release: %{RELEASE}
Summary: The Settings app: a host for the settings pages of other packages
License: MIT
URL: https://github.com/glennswest/stormsettings
VCS: git:https://github.com/glennswest/stormsettings#%{COMMIT}
Requires: filesystem
# Fonts are data files that the program reads.
Requires: default-fonts-core-sans

%description
stormsettings shows the settings pages that other packages install, as programs or
as Wasm components, finds them by search and opens them by name. It needs a Wayland
session. A static program in Rust.
Built from commit %{COMMIT}.

%install
cp -a %{STAGE}/. %{buildroot}/

%files
%attr(0755,root,root) /usr/bin/stormsettings
/usr/share/applications/org.stormcos.stormsettings.desktop
%dir /usr/share/stormsettings
%dir /usr/share/stormsettings/pages
%dir /usr/share/doc/stormsettings
/usr/share/doc/stormsettings/*
%dir /usr/share/licenses/stormsettings
/usr/share/licenses/stormsettings/*
