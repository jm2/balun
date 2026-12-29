# Security policy

## Supported versions

Balun is an alpha. Security fixes land on `main` and are included in the next release.
Report vulnerabilities in `main` and the latest published release.

| Version | Supported |
| --- | --- |
| `main` | ✅ |
| `0.3.x` | ✅ |
| `0.2.x` and earlier | ❌ Upgrade to 0.3 |

## Reporting a vulnerability

Use GitHub's private vulnerability reporting for
[jm2/balun](https://github.com/jm2/balun/security/advisories/new). Do not open a public issue or
pull request for a security problem. If the reporting form is unavailable, open an issue that
says only that you have a security report and how you can be reached privately, with no detail
of the problem. Include the affected component, a reproduction, and the impact you believe it
has. A sanitized packet capture or fixture is welcome; a real device ID, address, or `DeviceAuth`
value is not.

## What is in scope

- Network admission: the discovery prefix and port checks, the per-operation packet budgets,
  and typed-subnet search's confirmation, observation binding, and request budget.
- Credential handling: `DeviceAuth` must never be parsed, persisted, or printed, and advertised
  URLs must never be followed as given.
- Persisted state: the contents of `settings.json`, which must hold no credentials, stream URLs,
  or raw topology, and the `subnet-prefix` file, which holds only the last typed subnet and
  never authorizes a search.
- The stream transport: its refusal of proxies, redirects, DNS, and URL credentials, and the
  bounded size and time limits on device HTTP.
- Package contents and the release component policy.
- CI and release workflow permissions and their pinned tools.

## What is out of scope

- DRM and protected channels. Balun lists them and does not play them; bypasses are not wanted.
- HDHomeRun firmware and the device's own HTTP and UDP services; report those to SiliconDust.
- Your network, firewall, or tunnel configuration.
- Vulnerabilities in GTK, GStreamer, or other dependencies Balun does not ship. The CI
  security audit checks every dependency lock on each push and again daily, and a dependency bump
  is welcome as an ordinary pull request.

The macOS, Windows, and Android packages do ship GStreamer, FFmpeg, GLib, and GTK, from Homebrew,
MSYS2, and pinned source releases, so a fix in those libraries reaches their users only with a
Balun release. The daily [Bundled libraries](.github/workflows/bundled-libraries.yml) workflow
opens an issue when the macOS and Windows versions recorded at the last release move, or when
upstream releases a newer GStreamer, FFmpeg, GLib, GTK, Pango, HarfBuzz, or FreeType for the
Android package; the other Android sources are [checked by hand](android/README.md#layout) before
each release.

## What to expect

- An acknowledgement within a week.
- A fix, or an agreed plan, before any public disclosure; please allow time for it to land.
- Credit in the changelog and release notes if you want it.

Balun is a volunteer project, so these timelines are best effort.
