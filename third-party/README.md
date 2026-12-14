# Temporary dependency updates

These are the sources already selected by the COSMIC Settings lockfile. The two
parent crates constrain transitive dependencies to affected versions. Drop
each path override when the corresponding upstream pin accepts the fixed
dependency and the workspace tests and audit pass.

* [cosmic-mime-apps at 8fc81e8](https://github.com/pop-os/cosmic-mime-apps/tree/8fc81e8857e46c018ea21ab985aaf30ac853c007)
  uses quick-xml 0.41 and the equivalent XML 1.0 normalization API. Source
  and fixtures are included under MPL-2.0.
* [cryoglyph at e429a02](https://github.com/iced-rs/cryoglyph/tree/e429a025df36ab8145708acb309080ae3deec17a)
  uses lru 0.18.2, keeping the wgpu 28 and cosmic-text 0.19 APIs used by
  libcosmic. Its library sources are included under the MIT license. The
  manifest omits upstream benchmark and example dependencies.
