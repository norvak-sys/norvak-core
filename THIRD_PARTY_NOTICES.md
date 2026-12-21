# NORVAK Core · Third-party notices

Original NORVAK source is covered by the [MIT License](LICENSE). Third-party materials retain their own terms. This inventory is incomplete for binary redistribution.

## Historical R02 inventory and scope

[Windows package inventory](docs/windows-r02.csv) records version, dependency category, declared license expression, source repository and the names of top-level license files found in the local registry. It includes build tools separately. Source packages are not all shipped as separate files. The Rust executable statically incorporates selected code and data. A dependency graph alone cannot establish final linkage or fulfill license obligations.

- eframe, egui, egui-winit, egui_glow, epaint and related crates, 0.29.1, [egui project](https://github.com/emilk/egui/tree/0.29.1), MIT OR Apache-2.0 for the code. Review the bundled eframe window icon (data/icon.png) separately before release.
- [sysinfo](https://github.com/GuillaumeGomez/sysinfo), 0.33.1, MIT.
- [nvml-wrapper](https://github.com/rust-nvml/nvml-wrapper), 0.13.0, MIT OR Apache-2.0.
- [windows-sys](https://github.com/microsoft/windows-rs), 0.61.2, MIT OR Apache-2.0. Other binding versions are listed separately in the inventory.
- NVIDIA NVML and the OpenGL driver are external system components. No NVIDIA driver or DLL is included. Microsoft runtime and Windows DLLs observed at runtime are not copied into the distribution.

## Embedded font data

The following notices are from the locally resolved epaint_default_fonts 0.29.1 crate. The upstream files remain authoritative.

| Resource | Included text |
|---|---|
| Ubuntu-Light.ttf | [Ubuntu Font Licence 1.0](docs/font-notices/UFL.txt) |
| NotoEmoji-Regular.ttf | [SIL Open Font License 1.1](docs/font-notices/OFL.txt) |
| Hack-Regular.ttf | [Source Foundry and upstream notices](docs/font-notices/Hack-Regular.txt) |
| emoji-icon-font.ttf | [John Slegers, MIT](docs/font-notices/emoji-icon-font-mit-license.txt) |

## Release gate

Before distribution, verify embedded font copyright records, upstream icon provenance, artifacts and enabled features. Collect applicable copyright and permission texts from each selected dependency and its upstream repository, preserve applicable Apache NOTICE and modification notices, and review the Rust standard library, native toolchain and redistributable runtime terms. In particular, some downloaded egui and AccessKit packages lack a top-level license file. A successful license-expression check does not supply these texts. No release authorization is implied.

## R03 research builds

The [Windows inventory](docs/windows-r03.csv) records the active package versions and registry license expressions for each selected graph including build tools. It does not imply redistribution permission. The independent laboratories use eframe and egui 0.29.1 or 0.38.0, WGPU, Windows bindings and system graphics APIs. Do not distribute laboratory binaries with the application. Review modern font and shaping packages, icon and font notices separately before any migration. DirectWrite references system fonts locally. No system font or NVIDIA driver is bundled. The previous release gate still applies.

The 0.38.0 experiment uses the same Ubuntu-Light.ttf and UFL.txt as 0.29.1, verified by SHA-256. Its package uses the SPDX name Ubuntu-font-1.0. Only this package version receives the corresponding license entry. The emoji font binary differs. See the [icon subset notice](docs/font-notices/egui-icons.txt) and the existing MIT text. Check trademarks and artwork rights separately before redistribution.

## R04 production build and isolated reference

The current Fusion binary uses eframe, egui, egui-winit, egui_glow and epaint 0.38.0. The [R04 Windows inventory](docs/windows-r04.csv) lists the selected packages, license expressions and repositories by graph. The old 0.29.1 dependencies are retained for the isolated historical experiment. The optional paired client also uses the new renderer. The no-default-features engine has no eframe dependency.

Font shaping uses harfrust 0.15.0, copyright HarfBuzz developers and Yevhenii Reizner, under the [MIT license](docs/font-notices/harfrust-MIT.txt). Font access uses skrifa 0.49.0 with read-fonts 0.46.0 and font-types 0.12.7 from Fontations. See the [skrifa MIT text](docs/font-notices/skrifa-MIT.txt). The package also offers Apache-2.0. Bundled data from epaint_default_fonts 0.38.0 has separate terms. The [font hashes](docs/font-notices/r04-sha256.txt) distinguish packaged assets from evidence of actual runtime selection. No system font files are copied. The embedded icon subset and emoji font require the corresponding MIT notice. Ubuntu and Noto remain subject to their own font licenses. Review the application icon, third-party marks and all remaining distribution notices before release.

## R05 · optional lab tool

Intel PresentMon 2.6.1 x64 console, MIT, [release](https://github.com/GameTechDev/PresentMon/releases/tag/v2.6.1), [license copy](docs/PresentMon-LICENSE.txt). The external binary is excluded from source control and the review archive. No CapFrameX or FerrisETW code is included. The separate Pulse lab uses windows-sys 0.61.2 under MIT OR Apache-2.0. No new application dependency.
