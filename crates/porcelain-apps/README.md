# Apps from .deb and .rpm files

A double click on such a file opens a small window (`porcelain-files --install`), which runs
`porcelain-apps install FILE`. After that the app is in search and the dock like any other.

## Where they live
The system itself can't be changed, so these apps get a small Linux of their own: one Debian for all
`.deb` files, one Fedora for all `.rpm` files, downloaded when the first one needs it. They're folders
of the person who installed the app, in `~/.local/share/porcelain-apps`. Nothing needs an administrator.

| | |
|---|---|
| `debian/1`, `2`… | the system, before and after each change |
| `debian/now` | the one in use |
| `homes/debian.discord` | an app's own data, which it thinks is the home folder |
| `apps.json` | what is installed |

Every change is made in a copy, which costs no space on our disk (reflinks) and takes a moment. Only when
all went well does `now` point to it. Whatever goes wrong, or is cancelled, leaves the old one as it was.

## What an app sees
Its own data, Documents, Pictures, Music, Videos, Downloads, and disks that are plugged in. Not the rest of
the home folder. It talks to the desktop like all others do, so this keeps order and is no wall against
an app that wants to do harm.

## Reading a file
A file from the internet is read by `porcelain-package-reader` in a locked room (`porcelain-room`), before
anybody decided to install it. What it says is checked again.

## Our list
`data/apps`, one file for each app. It isn't needed to install one: an app that isn't on it asks first.

| Key | |
|---|---|
| `name` | what people call it |
| `deb`, `rpm` | what its packages are called |
| `from` | its maker's addresses. Another file with the same name isn't this app. Never a whole server that everybody can put files on: `github.com/maker/project`, not `github.com` |
| `deb update`, `rpm update` | where the newest file always is, or `github maker/project ending`. Only if its package doesn't bring an address for updates. For ARM: `deb update aarch64` |
| `picture` | which picture in the package, if the wrong one is found |
| `with` | packages it needs without saying so |
| `off` | programs of it that must not run |
| `needs` | `a driver` or `the system`: why it can't work here |
| `instead` | an app that can do the same |

## Updates
`porcelain-apps.timer`, once a day.
