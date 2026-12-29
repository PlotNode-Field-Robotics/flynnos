# FlynnOS Home Assistant apps (add-ons)

Each folder here is one Home Assistant app: `config.yaml`, `Dockerfile`, `run.sh`
and a README. The repository is itself an app repository (`repository.yaml`), so
you add `https://github.com/PlotNode-Field-Robotics/flynnos` under Settings, Add-ons,
Add-on store, three-dot menu, Repositories.

## How the images get to the Yellow

The Yellow does not compile anything. The workflow
[`addon-images.yml`](../.github/workflows/addon-images.yml) builds the apps on
GitHub's free runners (native arm64 for `aarch64`, native x86_64 for `amd64`, no
QEMU) and pushes

```
ghcr.io/plotnode-field-robotics/aarch64-addon-<app>:<version>
ghcr.io/plotnode-field-robotics/amd64-addon-<app>:<version>
```

plus a `sha-<commit>` tag for each. Each app's `config.yaml` has
`image: ghcr.io/plotnode-field-robotics/{arch}-addon-<app>`; Home Assistant fills in
`{arch}` and pulls the tag equal to `version`. With `image:` set the Supervisor
never builds on the device.

- **Pull requests** start the workflow only when something under `addons/` or the
  workflow file changes. They build the apps whose inputs changed, for both
  architectures, and push nothing. An app's inputs are its folder here,
  `.dockerignore` and the workflow; an app with a crate under `crates/` also has
  that crate, any crate it reaches through `path =`, the root `Cargo.toml`,
  `Cargo.lock`, `rust-toolchain.toml` and `.cargo/`. The amd64 image is kept as
  the workflow artifact `addon-image-<app>-amd64` (a `docker save` tarball, 7
  days) for other workflows (`docker load -i image.tar`).
- **Push to main** builds and pushes the apps whose inputs changed since the last
  successful run on main (every app if there is none to compare with). The
  `publish` job is the only one with
  `packages: write`; it uses `GITHUB_TOKEN` and no other secret. It also attaches a
  GitHub build provenance attestation (keyless, `gh attestation verify
  oci://ghcr.io/... --repo PlotNode-Field-Robotics/flynnos`). Home Assistant itself
  does not verify signatures on third-party apps (the old `codenotary` key is
  ignored), so this is for people, not for the Supervisor.

## Release an app

1. Change the code, and bump `version` in `addons/<app>/config.yaml` (quoted).
2. Merge to main. The workflow builds and pushes both images with that version tag.
3. Home Assistant offers the update.

A version tag is never overwritten: if you merge a change without bumping
`version`, only `sha-<commit>` is pushed and the run says so. If the registry
cannot be asked whether the tag exists (network or server error, three tries),
the job fails rather than risk re-pushing a released version. HA only looks at
`version`, so an unbumped change would not reach the Yellow anyway.

## Add an app

1. Create `addons/<app>/` with `config.yaml`, `Dockerfile`, `run.sh` and a README.
   - `config.yaml` needs `image: ghcr.io/plotnode-field-robotics/{arch}-addon-<app>`
     and `version`.
   - The Dockerfile is built with the **repository root** as context
     (`docker build -f addons/<app>/Dockerfile .`), so copy from `addons/<app>/` and
     build from the checkout. Do not fetch source at build time. Pin base images
     by tag and digest in a plain `FROM` line (Dependabot updates them).
2. Add `<app>` to the `apps` list in the `changes` job of `addon-images.yml`
   (both build matrices come from it). That is the only workflow change.
3. Open a PR: the build proves the image builds on arm64 and amd64.
4. After the first publish on main, make the new packages public (below).

## Packages must be public (one-time per app, per architecture)

GitHub creates a new container package **private**, and linking it to this public
repo (the `org.opencontainers.image.source` label does that) does not change its
visibility. The Yellow pulls with no credentials, so for each package, once:

1. Open `https://github.com/orgs/PlotNode-Field-Robotics/packages/container/<aarch64-addon-APP>/settings`
   (for example `aarch64-addon-eg4-reader`, `amd64-addon-eg4-reader`,
   `aarch64-addon-eero-reader`, `amd64-addon-eero-reader`,
   `aarch64-addon-ecoflow-reader`, `amd64-addon-ecoflow-reader`,
   `aarch64-addon-sok-reader`, `amd64-addon-sok-reader`,
   `aarch64-addon-flynnos-dashboards`, `amd64-addon-flynnos-dashboards`,
   `aarch64-addon-tentacle`, `amd64-addon-tentacle`).
2. Danger Zone, **Change visibility**, choose **Public**, type the package name,
   confirm. (This cannot be undone.)

The publish job checks an anonymous pull after each push and prints a warning with
this URL if the package is still private. Only the aarch64 packages matter for the
Yellow; make amd64 public too if you want to pull it elsewhere.
