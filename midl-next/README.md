# midl-next: staged definitions of the userland redesign

Written by the protocol-definitions session; Neo reviews the names. Nothing in `mikros-rt` or the C sysroot reads this
folder. Each service session moves ITS files into `midl/` (`git mv`, with the `.policy` file) in the same commits that
delete the old protocol and change its users, and removes the matching line from `remove.txt`. A file here with the
same path as one in `midl/` replaces it. `cargo test -p midlc` compiles `midl/` with this folder laid over it.

| New file | Replaces / adds | Moved by the session of |
|---|---|---|
| mikros.process/bootstrap.midl | the folder tree is ONE `View` handle (no NamespaceEntry) | processmgr, libc, mikros-rt |
| mikros.base/base.midl | adds status NO_VIEW | processmgr |
| mikros.service/services.midl | adds ServiceScope + `scope` | servicemgr |
| mikros.service/shutdown-events.midl | new | servicemgr, devicemgr |
| mikros.service/package-services.midl | replaces (push with the list) | servicemgr, pkgsvc |
| mikros.driver/package-drivers.midl | new; `driver/shutdown.midl` goes | devicemgr, pkgsvc |
| mikros.permissions/permsvc.midl | replaces broker.midl (Broker, Prompter) | permsvc |
| mikros.permissions/notes.midl | new (note-ins) | permsvc, pkgsvc, servicemgr |
| mikros.process/views.midl, restart.midl | new | processmgr, viewsvc, pkgsvc |
| mikros.fs/node.midl | adds Rights.MANAGE_ACL | file systems, viewsvc |
| mikros.packages/installer.midl, packages.midl | typed answers; Services and ServiceManifest go | pkgsvc |
| mikros.settings/admin.midl, preferences.midl | trimmed to values; `registry.midl` goes | settingsvc |
| mikros.session/accounts.midl | adds WatchUsers, OnUserRemoved | accountsvc |
| mikros.session/login.midl, session.midl | the one Login; no permission questions; `text-login.midl`, `authorization.midl`, `elevation.midl` go (password questions are permsvc questions); `BeginSession` | sessionmgr, console, greeter |
| mikros.seat/seat.midl, seats.midl | Seat moved from mikros.session; Seats (list, watch, screen switch) is new | seatsvc |
| mikros.time/clock.midl | SetTimezone leaves (a setting now) | timesvc |
