# Changelog

This file is maintained automatically by [release-please](https://github.com/googleapis/release-please).

GitHub Releases use this file as the release notes (full history through that tag).

## Unreleased

### Features

* **cli:** add `anyr decision` for typed `POST /api/v1/decisions` requests with flag or stdin JSON input. Known Decisions models are refused by chat-agent launchers. ([duyet/anyrouter#3550](https://github.com/duyet/anyrouter/issues/3550))

## [0.1.70](https://github.com/AnyRouterHQ/cli/compare/v0.1.69...v0.1.70) (2027-01-02)


### Features

* **prompt:** browse the library, trending, and count a use ([4c8d349](https://github.com/AnyRouterHQ/cli/commit/4c8d349092143f794d590519ff57e5489ca6a2e3))


### Bug Fixes

* hide a password in the t3 dry-run endpoint ([8c93095](https://github.com/AnyRouterHQ/cli/commit/8c93095ba1be4b1a3cae04a4fab9e6417439bddb))
* **prompt:** keep the picker and use count out of the browser build ([91b11c2](https://github.com/AnyRouterHQ/cli/commit/91b11c27c0ccba5333736ffd5e4479f2beb925d5))
* show the gateway on launcher dry-runs ([35487a4](https://github.com/AnyRouterHQ/cli/commit/35487a42b45bd1f2a8b4b77be721132a421d1ab0))

## [0.1.69](https://github.com/AnyRouterHQ/cli/compare/v0.1.68...v0.1.69) (2027-01-01)


### Features

* **machine:** let your tools read an fx session you share, read-only ([2cbbf34](https://github.com/AnyRouterHQ/cli/commit/2cbbf3419248ccbbb6028439171665e482fc557d))

## [0.1.68](https://github.com/AnyRouterHQ/cli/compare/v0.1.67...v0.1.68) (2027-01-01)


### Features

* **links:** tag help and relay links to anyrouter.dev with source ([28bc612](https://github.com/AnyRouterHQ/cli/commit/28bc612f864e887bca345b672b093ffcf1088ebf))
* **machine:** keep a session waiting for input after a turn, cap queued prompts ([6f319be](https://github.com/AnyRouterHQ/cli/commit/6f319be9d313c48d781715e7501923dbf339fe0f))
* **machine:** list each task's request id and times so a new caller can find it ([70ef0a1](https://github.com/AnyRouterHQ/cli/commit/70ef0a1312884fb8ca878833936acfb399d208ee))


### Bug Fixes

* **release:** start npm-publish from release-binaries after the upload ([3e75f8a](https://github.com/AnyRouterHQ/cli/commit/3e75f8a3ff085bce5d8d7bf01901aa8d7a8a89e3))

## [0.1.67](https://github.com/AnyRouterHQ/cli/compare/v0.1.66...v0.1.67) (2026-12-31)


### Features

* **machine:** control a running session and add three agents ([7621a3b](https://github.com/AnyRouterHQ/cli/commit/7621a3b2b90bfab3481c0a0fb23c96252b142eb5))


### Bug Fixes

* **machine:** allowlist the gateway anyr resolved ([78d29d0](https://github.com/AnyRouterHQ/cli/commit/78d29d08e43df9e578c1539ba1dc17a707887670))
* **machine:** close SCTP and UDP escapes in the agent sandbox ([cc26eee](https://github.com/AnyRouterHQ/cli/commit/cc26eeeb8e5b0f47b9e1f317676c7c6051c5c01f))
* **machine:** keep the musl build and the macOS sandbox profile legal ([5d8162a](https://github.com/AnyRouterHQ/cli/commit/5d8162ab7825b1d0d280b04913d91cc7942ab426))
* **machine:** keep the sandboxed agent off local network services ([76bd82c](https://github.com/AnyRouterHQ/cli/commit/76bd82c4f2cb52392bb0a94fae00e178f061f5a5))
* **machine:** refuse inbound sockets and drop capabilities ([7c504f6](https://github.com/AnyRouterHQ/cli/commit/7c504f6a3a64caedf14f5bae461400919bbafcb4))
* **machine:** refuse kernel control sockets in the macOS sandbox ([6c9206d](https://github.com/AnyRouterHQ/cli/commit/6c9206db5420295e8d99619b788e04ea015022f7))

## [0.1.66](https://github.com/AnyRouterHQ/cli/compare/v0.1.65...v0.1.66) (2026-12-29)


### Features

* **machine:** run read-only coding agents for your account (step 1) ([#599](https://github.com/AnyRouterHQ/cli/issues/599)) ([b1a117b](https://github.com/AnyRouterHQ/cli/commit/b1a117b8be9f52e9c8aaf0b39bd469c0d1cf64b7))

## [0.1.65](https://github.com/AnyRouterHQ/cli/compare/v0.1.64...v0.1.65) (2026-12-28)


### Bug Fixes

* **blood:** a lone esc in chat does not take the next key ([e1de5e9](https://github.com/AnyRouterHQ/cli/commit/e1de5e9bb64eea9ea3bbc73a7475af93a4408e65))
* **blood:** ctrl-c and pool off match the rust relay and prompt ([0bcc071](https://github.com/AnyRouterHQ/cli/commit/0bcc071798a40cd212766b4119aebda3eb605aa2))
* **rust:** keep the unwind stand-ins out of the dynamic symbol table ([a7bab5d](https://github.com/AnyRouterHQ/cli/commit/a7bab5d6cb4d329d97d5990398a8cabbf884606c))
* time a real edit in the build comparison ([f9c008c](https://github.com/AnyRouterHQ/cli/commit/f9c008c8ede8498bfc0a5bcee1a3275ef20e73d1))


### Performance Improvements

* **rust:** build the tls config on the first handshake ([70ac47c](https://github.com/AnyRouterHQ/cli/commit/70ac47cc99f4f3cb638d5fab8c1f36793660c93f))
* **rust:** drop libgcc_s on the linux gnu release ([10246a7](https://github.com/AnyRouterHQ/cli/commit/10246a7b3eef41e1636a741b1e0b0e905316dc6b))
* **rust:** resolve ip literals on the calling thread ([8d83fe0](https://github.com/AnyRouterHQ/cli/commit/8d83fe061ccd15c78255c499bb5a2a92998570f2))
* **rust:** reuse the whoami config for the profile list ([1c444e6](https://github.com/AnyRouterHQ/cli/commit/1c444e662f1fededd0d69b3136a8d1a87bffadab))
* **rust:** write schema json without a value tree ([588c0c5](https://github.com/AnyRouterHQ/cli/commit/588c0c53ffc663c2d3e97f91949a8fc802c74b34))

## [0.1.64](https://github.com/AnyRouterHQ/cli/compare/v0.1.63...v0.1.64) (2026-12-27)


### Bug Fixes

* **blood:** redraw a resized menu and keep a split arrow as one key ([15e388c](https://github.com/AnyRouterHQ/cli/commit/15e388ca8c54c5d371a714a782816731a9ab7f4a))
* keep the relay's quiet timers, make two screen tests prove something ([b323a9f](https://github.com/AnyRouterHQ/cli/commit/b323a9ff907e7bdbdb2cf2bd14fbe02861cea38c))
* **relay:** retry a handshake a window resize interrupts ([1421bda](https://github.com/AnyRouterHQ/cli/commit/1421bdafdf58f69fc572a19e7f0b442c79e374e8))
* **relay:** retry a timed handshake read that a signal interrupts ([b7b74a3](https://github.com/AnyRouterHQ/cli/commit/b7b74a32195f346595978482c233ab31433c4e73))
* show typing again after Ctrl-C at the hidden key prompt ([2d6082a](https://github.com/AnyRouterHQ/cli/commit/2d6082ab2dc4f9da7ca118d3cf3ecf1a35fd4432))

## [0.1.63](https://github.com/AnyRouterHQ/cli/compare/v0.1.62...v0.1.63) (2026-12-27)


### Bug Fixes

* a helper program that closes early no longer ends anyr ([d8e2322](https://github.com/AnyRouterHQ/cli/commit/d8e2322657496ec7be24add7dd1c191cdd43288d))
* create the model lock file owner-only, as the Blood build does ([dd86b36](https://github.com/AnyRouterHQ/cli/commit/dd86b36643ec7da21642ee38b253512f9cf26338))
* drop the unused exception table from the linux release link ([5392889](https://github.com/AnyRouterHQ/cli/commit/539288994f90fbf7fe067536abf40c5891d90c22))
* end the relay bridge on Windows, keep piped lines for the next reader ([91e6168](https://github.com/AnyRouterHQ/cli/commit/91e6168fb840313173f73828d795a735aab0cc3d))
* **launch:** fetch the model list with the other launch lookups ([19fc51a](https://github.com/AnyRouterHQ/cli/commit/19fc51a62d9bc4de0f3c068c77398a293d7a9de1))
* **launch:** keep the launch checks on their own threads ([64a4f40](https://github.com/AnyRouterHQ/cli/commit/64a4f40a3cfb73001f629170a8ac42b4d560037f))
* pack the JSON schema and the Modal helper with the help pages ([c1784f9](https://github.com/AnyRouterHQ/cli/commit/c1784f9889dd17f9757493f809f6ddb54ea560ef))
* **relay:** close the local socket when a request is cancelled ([7b91ea8](https://github.com/AnyRouterHQ/cli/commit/7b91ea854ef9488ba37c109ce80b1add60bb9d5d))
* **relay:** end the bridge with the request, stay silent after a cancel ([7e9bffb](https://github.com/AnyRouterHQ/cli/commit/7e9bffb84c1f15b110271baec0a0324cf245d64f))
* **team:** build the OpenCode agent map by insertion ([5faec62](https://github.com/AnyRouterHQ/cli/commit/5faec6239aa46c7e55c23d7fa394339895074224))
* **update:** discard a swap that is still locked after the wait ([9e3e7d1](https://github.com/AnyRouterHQ/cli/commit/9e3e7d1f364876a3203fa04d00cbf6f5a5cfc394))
* **update:** retry a windows file lock while swapping the binary ([8db1250](https://github.com/AnyRouterHQ/cli/commit/8db12503859c93c8b95043dc85de58e31f70789d))
* wait on non-blocking stdin and keep going when stderr is closed ([4c01932](https://github.com/AnyRouterHQ/cli/commit/4c01932b045192b67b2d8ee013155402fd9c4941))

## [0.1.62](https://github.com/AnyRouterHQ/cli/compare/v0.1.61...v0.1.62) (2026-12-27)


### Bug Fixes

* **blood:** copy, follow and list odd files like Rust ([456fa19](https://github.com/AnyRouterHQ/cli/commit/456fa19505558df1e9f193790a23e6be23b7ff9e))
* **blood:** follow links and write files in place ([07cdb60](https://github.com/AnyRouterHQ/cli/commit/07cdb6008e31a15af110db2ffddee7b4485b8904))
* **blood:** keep the URL password off the screen, fail on a cut reply, name errno and certificate faults ([81c651e](https://github.com/AnyRouterHQ/cli/commit/81c651ef3f5cbd405b1403b733712ed376b853be))
* **blood:** make every shared test pass on Windows ([8a83613](https://github.com/AnyRouterHQ/cli/commit/8a836134e16b305e0006dfa6e3e70372743dd1f9))
* **blood:** open closed standard streams on /dev/null before main ([d26a59b](https://github.com/AnyRouterHQ/cli/commit/d26a59bfca2356cbce60e3d10fc8251516add681))
* **blood:** read base URLs, proxies and replies as Rust does ([9d333cb](https://github.com/AnyRouterHQ/cli/commit/9d333cbb90582048b31a0c1ab9a54f76ada1b6b4))
* **blood:** read piped stdin of any size like Rust ([9a86d54](https://github.com/AnyRouterHQ/cli/commit/9a86d54d9f4ee8336017e6166235206ea5cf1f22))
* **blood:** refuse a key that cannot go in a header ([af9e221](https://github.com/AnyRouterHQ/cli/commit/af9e2212a48cd167626af421ba84d88d33beb7cb))
* **blood:** relay takes requests as large as Rust does ([4ae0cfd](https://github.com/AnyRouterHQ/cli/commit/4ae0cfdfe012e34c9d1f01840f767284ed6c7623))
* **blood:** report a failed stdout write and wait on a non-blocking pipe ([0f450ec](https://github.com/AnyRouterHQ/cli/commit/0f450ec4096473cafe96e637b5f5284a3ae64664))
* **blood:** say errors in plain words ([ef57808](https://github.com/AnyRouterHQ/cli/commit/ef578088907535285dddf0a3b4d11f0680f18b41))
* **blood:** say why a relayed connect failed, close a failed TLS socket once ([1675ba8](https://github.com/AnyRouterHQ/cli/commit/1675ba8836e0777f83cf1ccb8272131f682d68ab))
* build the browser version again, allow for how macOS runs a broken agent ([6f4de17](https://github.com/AnyRouterHQ/cli/commit/6f4de17e2c81d5aaa8e0fbdecc3ea245f0dbdadb))
* **chat:** do not read an empty finish_reason as the end of a reply ([a86e050](https://github.com/AnyRouterHQ/cli/commit/a86e050896434828804c5f7dc58a2db4e26222d2))
* **cli:** handle stdout errors instead of aborting ([9447794](https://github.com/AnyRouterHQ/cli/commit/94477942b2d71eccbc1ff8e0826f3c746ca0996b))
* **cli:** print no control bytes with empty lists and failed turns ([1da607e](https://github.com/AnyRouterHQ/cli/commit/1da607ebbe53a55707a4fab767f6be246c80d742))
* **cli:** read the environment and arguments without panicking ([dfc69f3](https://github.com/AnyRouterHQ/cli/commit/dfc69f3ac4ddf062d511a89114c167ef249c2475))
* **config:** keep settings in the user's home when Windows sets no HOME ([09164a2](https://github.com/AnyRouterHQ/cli/commit/09164a244bfd1368ca1545eb8e887aacff28cb7e))
* **config:** refuse a base URL without a host ([d9add9d](https://github.com/AnyRouterHQ/cli/commit/d9add9dea9f8673831c8f0710584ac1ea1185b1e))
* **http:** fail on a reply that is cut off ([834a083](https://github.com/AnyRouterHQ/cli/commit/834a083ce52a987efd3a918eb561820df7c50946))
* **http:** fail on a reply that is too big or not text ([469505a](https://github.com/AnyRouterHQ/cli/commit/469505a0864a242a27344e0e5408772b7891d01e))
* **http:** reach a proxy named by an IPv6 address ([566ccef](https://github.com/AnyRouterHQ/cli/commit/566ccef3ade1098aad3d2a402e7004bfca76638e))
* **http:** sign in to a plain-http proxy ([faccb8a](https://github.com/AnyRouterHQ/cli/commit/faccb8a407ec3b9648541538cef81093b2df5565))
* keep a base URL password off the screen, fail on a cut chunked reply ([126306f](https://github.com/AnyRouterHQ/cli/commit/126306ffcc336892d63a68069f254a242ee5e4bb))
* **launcher:** rank names with accents by characters, not bytes ([0212af0](https://github.com/AnyRouterHQ/cli/commit/0212af049878fdb09f66bb0265762882e83e695b))
* **logs:** refuse flags a single log or session list cannot use ([884054a](https://github.com/AnyRouterHQ/cli/commit/884054abf23947b279d516c432a932b3a6f6c89a))
* **models:** keep a huge context length from printing as -1 ([78c6c37](https://github.com/AnyRouterHQ/cli/commit/78c6c372bc5ced8cc56db110746974964f3aeedb))
* **update:** free the update lock at once ([c8b3154](https://github.com/AnyRouterHQ/cli/commit/c8b3154951280c187b5e10c0792815a9d3244130))
* **update:** keep an update staged by another install ([9ce6c56](https://github.com/AnyRouterHQ/cli/commit/9ce6c56b9404a8a983b19179cf2e2385fad4c015))

## [0.1.61](https://github.com/AnyRouterHQ/cli/compare/v0.1.60...v0.1.61) (2026-12-27)


### Bug Fixes

* **release:** build the Linux x86_64 file on a fixed Ubuntu ([b1db1d1](https://github.com/AnyRouterHQ/cli/commit/b1db1d12191e45a4c808bee3934318ecb102017e))
* **release:** publish the checksums before the binaries ([b6b1e5f](https://github.com/AnyRouterHQ/cli/commit/b6b1e5f536e9224f468af9cb59b75d2a6a3e265a))

## [0.1.60](https://github.com/AnyRouterHQ/cli/compare/v0.1.59...v0.1.60) (2026-12-26)


### Bug Fixes

* **blood:** read the checksums of its own release files ([a27f0d0](https://github.com/AnyRouterHQ/cli/commit/a27f0d0a9c056f7a07da555ced41169451e1479f))
* **release:** start the per-language build from release-binaries ([eed8729](https://github.com/AnyRouterHQ/cli/commit/eed872956948ae3440065d917050f7081f7ce87a))

## [0.1.59](https://github.com/AnyRouterHQ/cli/compare/v0.1.58...v0.1.59) (2026-12-26)


### Features

* **blood:** save a crash report when the Blood build crashes ([4b59b53](https://github.com/AnyRouterHQ/cli/commit/4b59b53fb5073cb3ffb1e0f94678f1f387677a5c))
* **compare:** keep the tracking issue up to date from every run ([00fe6a0](https://github.com/AnyRouterHQ/cli/commit/00fe6a0ca8c3150cce8114a924207e8a8c24a617))
* **compare:** run daily and refresh the public report by itself ([58dc878](https://github.com/AnyRouterHQ/cli/commit/58dc8785e36a7552319d4c7b52029d29bd99b280))


### Bug Fixes

* **chat:** print the reply when a stream request gets plain JSON ([89b1d89](https://github.com/AnyRouterHQ/cli/commit/89b1d89c39150fd1fc59c5d84ebedc46340921c9))
* **cli:** keep the launch threads whenever a lookup may reach the gateway ([fa3217f](https://github.com/AnyRouterHQ/cli/commit/fa3217f45cdfc67a733285506c48c34fc2b679d9))
* **decision:** exit with the documented codes on HTTP errors ([39e1735](https://github.com/AnyRouterHQ/cli/commit/39e17357844ac1e4a21cce361a81084c726a201f))
* **logs:** reject --status and --model on logs sessions ([10b1244](https://github.com/AnyRouterHQ/cli/commit/10b1244fdca2f177f4e15d3b5897823ce67caef1))
* **models:** keep every alias flag when several are saved ([8177965](https://github.com/AnyRouterHQ/cli/commit/81779653c71104bc623477ecd7ea7bbfeba90bf7))
* **task:** take the default model from the chosen profile ([647cd49](https://github.com/AnyRouterHQ/cli/commit/647cd49027cb4d4acdafc519a7d606ba483c4bd9))
* **term:** exit when the terminal goes away without a hangup signal ([2655558](https://github.com/AnyRouterHQ/cli/commit/26555580f856b0fc6b110c590930838540704f67))
* **term:** notice a closed terminal on macOS every time ([b10b796](https://github.com/AnyRouterHQ/cli/commit/b10b796befa360bc192edf98868824f2298bd333))
* use the merged MCP tools and report missing models clearly ([#584](https://github.com/AnyRouterHQ/cli/issues/584)) ([c289b01](https://github.com/AnyRouterHQ/cli/commit/c289b01c8aebbf7e69bcf8aa33fd7508d0058ba8))


### Performance Improvements

* **cli:** build the schema map without deep copies ([b73ab7b](https://github.com/AnyRouterHQ/cli/commit/b73ab7b64675de3645c9306c6999516a3dfb30d7))
* **cli:** read the output schemas without unpacking the help pages ([97a6b11](https://github.com/AnyRouterHQ/cli/commit/97a6b1166ba36285a1c8048bfbd4759e52ba2055))
* **cli:** start launch threads only when there is something to wait for ([782d836](https://github.com/AnyRouterHQ/cli/commit/782d836ae8d1b7af0cb7e88de8484458de14b3ed))

## [0.1.58](https://github.com/AnyRouterHQ/cli/compare/v0.1.57...v0.1.58) (2026-12-25)


### Features

* **launch:** give launched agents AnyRouter's skills ([0c36392](https://github.com/AnyRouterHQ/cli/commit/0c3639250466ac7add2b2c0e971d5aa7238f00c7))
* **launch:** list every model and run a model team in OpenCode and Kilo ([0c36392](https://github.com/AnyRouterHQ/cli/commit/0c3639250466ac7add2b2c0e971d5aa7238f00c7))
* **launch:** run a model team in Codex, Grok and Crush ([0c36392](https://github.com/AnyRouterHQ/cli/commit/0c3639250466ac7add2b2c0e971d5aa7238f00c7))
* **mcp:** connect Pi and Qwen Code to the AnyRouter MCP server ([0c36392](https://github.com/AnyRouterHQ/cli/commit/0c3639250466ac7add2b2c0e971d5aa7238f00c7))

## [0.1.57](https://github.com/AnyRouterHQ/cli/compare/v0.1.56...v0.1.57) (2026-12-25)


### Features

* **artifact:** publish one MP4 or WebM file, up to 100 MB ([#567](https://github.com/AnyRouterHQ/cli/issues/567)) ([2afb391](https://github.com/AnyRouterHQ/cli/commit/2afb3912d8d18ab0062c886b914673ef22eebef2))
* **launch:** run anyr claude with a team of models ([#570](https://github.com/AnyRouterHQ/cli/issues/570)) ([e9dfa00](https://github.com/AnyRouterHQ/cli/commit/e9dfa004a09ae47cf45f05e0f480437e62b92b48))
* **mcp:** call MCP tools from the shell, and a smaller binary ([#571](https://github.com/AnyRouterHQ/cli/issues/571)) ([5fd849c](https://github.com/AnyRouterHQ/cli/commit/5fd849c5a0d22842059e02555e02e40a51b8fc82))
* **prompt:** search, read, vote on, comment on and review prompts ([#574](https://github.com/AnyRouterHQ/cli/issues/574)) ([835fda2](https://github.com/AnyRouterHQ/cli/commit/835fda245d8a7a2a6b07f04c5f2eba193ecddc86))
* **rattle:** add bench-diff.sh and record 100-run medians ([3696247](https://github.com/AnyRouterHQ/cli/commit/3696247e89bb8fc8fe01e415d3c8bb77ab9a02ea))
* **rattle:** generate a shareable benchmark page from the history ([0d03252](https://github.com/AnyRouterHQ/cli/commit/0d03252d793272d410f73eb3d6c3ed68008c784d))
* **rattle:** match Rust at opt-level 3 and add the round loop driver ([358f120](https://github.com/AnyRouterHQ/cli/commit/358f1208c6c59d70eae821643e768935a533c78f))
* **rattle:** port the argument parser from parse.rs ([ac789da](https://github.com/AnyRouterHQ/cli/commit/ac789dadbe377bdd7501a0f32a1279e86134d3fe))
* **rattle:** port the secret masking from key.rs ([7354d4e](https://github.com/AnyRouterHQ/cli/commit/7354d4e903e94b06dc16f953a06db048b4821129))
* **rattle:** repeatable benchmark harness with a history log ([a7a0c78](https://github.com/AnyRouterHQ/cli/commit/a7a0c787b4eea534906fb8c68452d91b2e20c536))
* **t3:** set up T3 Code in one command, and add anyr acp ([#573](https://github.com/AnyRouterHQ/cli/issues/573)) ([d7eb9c1](https://github.com/AnyRouterHQ/cli/commit/d7eb9c16c6f069e0b4f6c7ff3a94c3c7c3d1e2a6))


### Bug Fixes

* **claude:** keep a gateway model out of the plain claude default ([#569](https://github.com/AnyRouterHQ/cli/issues/569)) ([6ff02f7](https://github.com/AnyRouterHQ/cli/commit/6ff02f78b0ce5aa688332119c25bdacffba5554b))
* **http:** do not cut off a model call after 30 seconds ([#572](https://github.com/AnyRouterHQ/cli/issues/572)) ([22828fb](https://github.com/AnyRouterHQ/cli/commit/22828fbd8bc77e3f63385a70187d603be465bf3f)), closes [#562](https://github.com/AnyRouterHQ/cli/issues/562)

## [0.1.56](https://github.com/AnyRouterHQ/cli/compare/v0.1.55...v0.1.56) (2026-12-20)


### Features

* **rattle:** add experimental Rattle port of civil.rs and feasibility report ([8ba8657](https://github.com/AnyRouterHQ/cli/commit/8ba865767c20d0f34b16faf4f03770873123d169))
* **rattle:** port sort.rs and add a GitHub Actions toolchain build ([21c80ab](https://github.com/AnyRouterHQ/cli/commit/21c80abbd3da1a33fc80e9ef342ca057bd78e945))
* **sandbox:** anyr sandbox with private GPU agent on Modal ([#501](https://github.com/AnyRouterHQ/cli/issues/501)) ([8dc96a5](https://github.com/AnyRouterHQ/cli/commit/8dc96a5381e8f97d681ef89d28c4c2d729c9288c))


### Bug Fixes

* **auth:** a failed device login points at the sign-in page, not the POST url ([44ff4f7](https://github.com/AnyRouterHQ/cli/commit/44ff4f77434b02d1574c9e1cbbee6bd760834a5c))
* **launch:** inflate gzip model lists and register grok models ([c22ff2f](https://github.com/AnyRouterHQ/cli/commit/c22ff2f37e595c73593d536c89c432b1417a717b))
* **launch:** inflate gzip model lists and register grok models ([54bdfa6](https://github.com/AnyRouterHQ/cli/commit/54bdfa6bdb86f538f49afaa55a11c7670a99fb40))
* **rattle:** avoid panicking slices and sign-strict parsing in ports ([bd03c0d](https://github.com/AnyRouterHQ/cli/commit/bd03c0d78562d203de2e1cefc059b82d362a239a))

## [0.1.55](https://github.com/AnyRouterHQ/cli/compare/v0.1.54...v0.1.55) (2026-12-11)


### Features

* **artifact:** publish MCP-source dashboards with --connection/--tool/--data-mode ([#520](https://github.com/AnyRouterHQ/cli/issues/520)) ([7223fb1](https://github.com/AnyRouterHQ/cli/commit/7223fb1c87648cba11450b764410373fc6c60f57))


### Bug Fixes

* **cli:** signed-out exit, completion, schema exits, usage errors, global flags, launcher order ([#518](https://github.com/AnyRouterHQ/cli/issues/518)) ([12e0e47](https://github.com/AnyRouterHQ/cli/commit/12e0e47ce8ea00fb9e06cd21610e57bc01618b34))

## [0.1.54](https://github.com/AnyRouterHQ/cli/compare/v0.1.53...v0.1.54) (2026-12-10)


### Features

* **login:** name the default agent and model in the first sign-in summary ([8a9825e](https://github.com/AnyRouterHQ/cli/commit/8a9825ec1c3058b1f2a6aad7687ee6b87a3f213e))


### Bug Fixes

* **launcher:** close the gap under the logo, say the account once, drop "fx fx" ([8f0238e](https://github.com/AnyRouterHQ/cli/commit/8f0238eeb424d6eb94269d868a89f59fac1be488))
* **launcher:** home card pass 3 for design A ([6a8fe35](https://github.com/AnyRouterHQ/cli/commit/6a8fe351320b0aa184b4e068d7294a413fc48d59))

## [0.1.53](https://github.com/AnyRouterHQ/cli/compare/v0.1.52...v0.1.53) (2026-12-10)


### ⚠ BREAKING CHANGES

* **cli:** --json answers are {ok,data}, failures {ok:false,error}
* **cli:** exit codes follow design A

### Features

* **agents:** launch codex again ([2b7e1f4](https://github.com/AnyRouterHQ/cli/commit/2b7e1f46c13c2c8f09aa4c7e3880b5735566350d))
* **cli:** --json answers are {ok,data}, failures {ok:false,error} ([cbe36e4](https://github.com/AnyRouterHQ/cli/commit/cbe36e43662ab86cd35d3635bf1301f820e5cc25))
* **cli:** design A phase 2, exit codes, envelope, preflight cards ([b16ad6f](https://github.com/AnyRouterHQ/cli/commit/b16ad6f4936426c059089eb8568924f40d8f58fa))
* **cli:** exit codes follow design A ([e5dd93f](https://github.com/AnyRouterHQ/cli/commit/e5dd93f28acdccbf9115a805dbb118133882fc55))
* **launcher:** today's spend and the editors line on the home card ([b62116b](https://github.com/AnyRouterHQ/cli/commit/b62116b7416fb64b9ec92548497da13aac2537a4))
* **launch:** stop with a plain next step on 402, 403 and 429 ([6a06037](https://github.com/AnyRouterHQ/cli/commit/6a060374d52352c26cb9312fc104edb534c1e21a))
* **login:** the first sign-in says which agents are installed ([12a9823](https://github.com/AnyRouterHQ/cli/commit/12a98231406c24f0b68fed3041bfcd437495c993))


### Bug Fixes

* **cli:** smoke expects the design A exit codes for 401, 402 and 429 ([7872eaa](https://github.com/AnyRouterHQ/cli/commit/7872eaa68c3984f74ed02e2c3d5cb713c5b97d9f))
* **cli:** wasm closure type and smoke script for the stdout error envelope ([1fe6295](https://github.com/AnyRouterHQ/cli/commit/1fe62958ff237d7759493306d5dcc29888fceaeb))
* **config:** a saved agent id anyr does not launch is still no preference ([78b0728](https://github.com/AnyRouterHQ/cli/commit/78b0728991927dcbdd4b5fa295debe7e10448961))

## [0.1.52](https://github.com/AnyRouterHQ/cli/compare/v0.1.51...v0.1.52) (2026-12-10)


### Features

* **agents:** agent set &lt;id&gt; model|effort|slots.TIER &lt;value&gt; ([63b6e5f](https://github.com/AnyRouterHQ/cli/commit/63b6e5fb66a5a150779a2a343a8c5a4b8d94aee2))
* **cli:** --no-input never prompts, opens the launcher or a browser ([596f2a1](https://github.com/AnyRouterHQ/cli/commit/596f2a19ee5e1a3175bc82f0666bc2f0267acf1d))
* **cli:** design A agent set, saved effort and --no-input ([d667eee](https://github.com/AnyRouterHQ/cli/commit/d667eeec88e9cfb8b9d88ffdc4839898596b31c6))


### Bug Fixes

* **agents:** format the agent set change and show a saved effort on the home row ([ab029ac](https://github.com/AnyRouterHQ/cli/commit/ab029acf2f9868e3555ff69e10ede58b3b1485ac))

## [0.1.51](https://github.com/AnyRouterHQ/cli/compare/v0.1.50...v0.1.51) (2026-12-09)


### Bug Fixes

* **hint:** point the management-key hint at a page that exists ([#496](https://github.com/AnyRouterHQ/cli/issues/496)) ([a663e6a](https://github.com/AnyRouterHQ/cli/commit/a663e6ac8896029226783c72179d7d911f15ea5d))
* **tls:** correct the no-ML-KEM fallback doc and forbid a provider-less builder ([#497](https://github.com/AnyRouterHQ/cli/issues/497)) ([0fcdb80](https://github.com/AnyRouterHQ/cli/commit/0fcdb8002299a35895da08895a95a450bdb4e1f4)), closes [#475](https://github.com/AnyRouterHQ/cli/issues/475)

## [0.1.50](https://github.com/AnyRouterHQ/cli/compare/v0.1.49...v0.1.50) (2026-12-07)


### Bug Fixes

* **launch:** stop capping Claude's context window at 1M ([5596769](https://github.com/AnyRouterHQ/cli/commit/5596769c44b8d71d0a1b10fceea5c0af94a54c27))


### Performance Improvements

* **launch:** ask for the one model's window before the catalog ([20eba03](https://github.com/AnyRouterHQ/cli/commit/20eba03032f80571434d73f201ef006213618c37))

## [0.1.49](https://github.com/AnyRouterHQ/cli/compare/v0.1.48...v0.1.49) (2026-12-04)


### Features

* **tls:** offer hybrid post-quantum key exchange (X25519MLKEM768) ([#472](https://github.com/AnyRouterHQ/cli/issues/472)) ([811f976](https://github.com/AnyRouterHQ/cli/commit/811f9766e7e67f74c0e3a5c002da8d1d2a0bb2ab))

## [0.1.48](https://github.com/AnyRouterHQ/cli/compare/v0.1.47...v0.1.48) (2026-12-04)


### Bug Fixes

* **config:** keep unread keys through every write; name an unusable proxy ([#460](https://github.com/AnyRouterHQ/cli/issues/460)) ([0ca04c6](https://github.com/AnyRouterHQ/cli/commit/0ca04c6c0d17ce12e3c92473459bfb9bcb845432))
* **launcher:** Ctrl+Alt chord, login --profile active, sign-in hint, ignored signals ([#465](https://github.com/AnyRouterHQ/cli/issues/465)) ([b53dcfe](https://github.com/AnyRouterHQ/cli/commit/b53dcfe28dadcf378c3f2e001f9bfc0735c707ac))
* **launcher:** name an ignored proxy on timeouts, one-line notices, one phrase per action ([#466](https://github.com/AnyRouterHQ/cli/issues/466)) ([fa0c4e1](https://github.com/AnyRouterHQ/cli/commit/fa0c4e153306945ea07f694c7f44fa2a7887e7ec))
* **launcher:** one footer grammar, one account shape, honest copy, pickers sized to the window ([#459](https://github.com/AnyRouterHQ/cli/issues/459)) ([90870b7](https://github.com/AnyRouterHQ/cli/commit/90870b7cdcdf0cb04febb2898ca1483024beb606))
* **launcher:** restore the terminal on abort, wake on reports, keep the active account ([#461](https://github.com/AnyRouterHQ/cli/issues/461)) ([fe99843](https://github.com/AnyRouterHQ/cli/commit/fe9984303e51a7a3757295857db0e780fe78d69e))
* **launcher:** wake the loop by pipe so a key is never lost to a report ([a93a7ac](https://github.com/AnyRouterHQ/cli/commit/a93a7ac846d5fdea140841c0a276379d2323ea14))
* **opencode:** open the 2.x TUI without a root --model flag ([19bb751](https://github.com/AnyRouterHQ/cli/commit/19bb7510b08547c895da93f2978f00b100c792e3))
* **tui:** pickers follow the terminal's capabilities and keep the screen ([#467](https://github.com/AnyRouterHQ/cli/issues/467)) ([ba16242](https://github.com/AnyRouterHQ/cli/commit/ba162429bc2513fb01119438e670bd0a1947c9c2))

## [0.1.47](https://github.com/AnyRouterHQ/cli/compare/v0.1.46...v0.1.47) (2026-12-03)


### Features

* **launcher:** restart into a build staged while the launcher is open ([#456](https://github.com/AnyRouterHQ/cli/issues/456)) ([b8ae056](https://github.com/AnyRouterHQ/cli/commit/b8ae056f6c35f7e3fe4f95f26c632bc94f80159c))


### Bug Fixes

* **launcher:** default-agent picker, scrolling help, one name per thing, wordmark and full-width bar ([#450](https://github.com/AnyRouterHQ/cli/issues/450)) ([7c5254b](https://github.com/AnyRouterHQ/cli/commit/7c5254bc3ffda8b0a56e9f969324afad767200ab))
* **launcher:** one lookup deadline, proxies, terminal restore on signals, installer cwd, idle wakeups ([#453](https://github.com/AnyRouterHQ/cli/issues/453)) ([f0f4570](https://github.com/AnyRouterHQ/cli/commit/f0f45709094a8920f330534928eca58630b0e8a6))
* **launcher:** responsive Home header with in-place loading slots ([#455](https://github.com/AnyRouterHQ/cli/issues/455)) ([72e5954](https://github.com/AnyRouterHQ/cli/commit/72e59546feeeff84a52b48d3fa5642b1c5218233))
* **launcher:** tie account lookups, logins and agent sign-in to their own account ([#451](https://github.com/AnyRouterHQ/cli/issues/451)) ([e8739e0](https://github.com/AnyRouterHQ/cli/commit/e8739e06ed395b5fd360e91ad4c26e70eeb3af72))

## [0.1.46](https://github.com/AnyRouterHQ/cli/compare/v0.1.45...v0.1.46) (2026-12-03)


### ⚠ BREAKING CHANGES

* **launcher:** one simple launcher; drop codex ([#439](https://github.com/AnyRouterHQ/cli/issues/439))

### Features

* **chat:** run the Apple system model in process and list it in the picker ([#442](https://github.com/AnyRouterHQ/cli/issues/442)) ([20236ac](https://github.com/AnyRouterHQ/cli/commit/20236ac47501bd8b76b9a2a0a4a1b5766c04a50c))
* **chat:** slash commands, line editing, tool agent, and anyr extract ([#438](https://github.com/AnyRouterHQ/cli/issues/438)) ([493d393](https://github.com/AnyRouterHQ/cli/commit/493d393bc9f3e474bf2beb07e0217708e715af89))
* **launcher:** one simple launcher; drop codex ([#439](https://github.com/AnyRouterHQ/cli/issues/439)) ([c0361af](https://github.com/AnyRouterHQ/cli/commit/c0361af7e36e5a6cfb7ed00ced22c262e3a5d680))


### Bug Fixes

* **chat:** stop macOS EINVAL flake in chat login test; name a reset stream ([#440](https://github.com/AnyRouterHQ/cli/issues/440)) ([0bb5dd8](https://github.com/AnyRouterHQ/cli/commit/0bb5dd8477ebf338b32aebd9375681cd1b858db8))
* **ci:** bound relay doctor and pick live-checked agent models ([#436](https://github.com/AnyRouterHQ/cli/issues/436)) ([38bc702](https://github.com/AnyRouterHQ/cli/commit/38bc702163ac888362d03ae452052f52458b132e))
* **config:** never treat an unparsable config.yaml as empty; keep logins on the right account ([#445](https://github.com/AnyRouterHQ/cli/issues/445)) ([712441f](https://github.com/AnyRouterHQ/cli/commit/712441fffb04f949b96bf3e9d70030f8b3d1b1d1))
* **goose:** map portable flags after run, where goose accepts them ([#449](https://github.com/AnyRouterHQ/cli/issues/449)) ([9f5c2b4](https://github.com/AnyRouterHQ/cli/commit/9f5c2b495560a74ce33b773f514d9e5b1d2d9057))
* **launcher:** keys, screens, messages and terminal polish from the [#439](https://github.com/AnyRouterHQ/cli/issues/439) review ([#444](https://github.com/AnyRouterHQ/cli/issues/444)) ([75a8273](https://github.com/AnyRouterHQ/cli/commit/75a827331df14689cf98bd698b0939a2edc8c0ee))
* **launcher:** open the model picker at once offline and cap launch lookups ([#443](https://github.com/AnyRouterHQ/cli/issues/443)) ([139ee83](https://github.com/AnyRouterHQ/cli/commit/139ee835ce3ad0c6355c45207b75f0d8b84e67ad))
* **launcher:** readable AR logo, folded agent list and Home shortcut rows ([#446](https://github.com/AnyRouterHQ/cli/issues/446)) ([f5a92e9](https://github.com/AnyRouterHQ/cli/commit/f5a92e93ff9c5a5d1dc803b61d14215b125b589e))
* **launcher:** retry transient 503s, keep the last good account, show why ([#447](https://github.com/AnyRouterHQ/cli/issues/447)) ([485f203](https://github.com/AnyRouterHQ/cli/commit/485f203e8652453a7ee04e9fbbd76df8aee221c7))
* **models:** every model pick stores auto like config set ([#441](https://github.com/AnyRouterHQ/cli/issues/441)) ([f8c0b05](https://github.com/AnyRouterHQ/cli/commit/f8c0b05a60f48dcb60cfd90016feb6a85cffa813))

## [0.1.45](https://github.com/AnyRouterHQ/cli/compare/v0.1.44...v0.1.45) (2026-11-22)


### Bug Fixes

* **keys:** use a management key for update, revoke and audit delete ([#352](https://github.com/AnyRouterHQ/cli/issues/352)) ([4fe75cf](https://github.com/AnyRouterHQ/cli/commit/4fe75cf54d6fe9a67a9b8f9a1bd6a054626e3352))
* **launch:** drop fx --effort with a notice; custom connections never send it ([0a3b954](https://github.com/AnyRouterHQ/cli/commit/0a3b954cb9aa48f05e42eff7e3fde8a1cb48914b))

## [0.1.44](https://github.com/AnyRouterHQ/cli/compare/v0.1.43...v0.1.44) (2026-11-20)


### Features

* **agents:** add anyr agents list|get|set|unset|install and login --key-stdin ([d756aff](https://github.com/AnyRouterHQ/cli/commit/d756aff2da7d6d559da25d8353f088bb062db6b0))
* **auth:** auth list|add|rename|remove and auth status --local ([3543204](https://github.com/AnyRouterHQ/cli/commit/3543204648b49a63f67194fbc037cb2d8f763ab8))
* **credits:** add credits balance and history ([26b86fc](https://github.com/AnyRouterHQ/cli/commit/26b86fc1a3eee4f977fde4b1f054ac4daaccdc17))
* **exit:** add exits 6 confirm_required, 7 network and 8 payment_required ([9970b71](https://github.com/AnyRouterHQ/cli/commit/9970b71710cc0a24a7e472dbda0cefd15c736ead))
* **install:** add install.ps1, a native Windows installer ([031de8b](https://github.com/AnyRouterHQ/cli/commit/031de8bf8bd0cac45ede5ea9f6b4bafa12e74da1))
* **install:** support Windows and OTEL endpoint for telemetry ([12f673c](https://github.com/AnyRouterHQ/cli/commit/12f673cc66bebc51a44e6e2853f74fcdbcca7dc3))
* **keys:** add --if-missing to keys create and --if-exists to delete verbs ([bc1edac](https://github.com/AnyRouterHQ/cli/commit/bc1edace540dcda2db3d994b1a81d1f02ef26dc9))
* **keys:** add keys rotate ([2daae9b](https://github.com/AnyRouterHQ/cli/commit/2daae9b6e213a2a97990cf9d95eee9e3fa632205))
* **launch:** prove the launcher works without a TTY; HUD prints the command it ran ([7a3d779](https://github.com/AnyRouterHQ/cli/commit/7a3d7796dbc2cf708d91d255d0419f6806ecf554))
* **mcp:** connect the gateway in search mode by default ([76bc677](https://github.com/AnyRouterHQ/cli/commit/76bc677d044176ce8e562599cf7a1b71b7253134))
* **report:** add anyr report and last-error.json ([386e9fe](https://github.com/AnyRouterHQ/cli/commit/386e9fef9032dac38ac025ef01475ed25492da54))
* **schema:** add anyr schema, a typed command map for agents ([03d662d](https://github.com/AnyRouterHQ/cli/commit/03d662d92e9bd23fcc8854eca16eac0d10d11188))
* **schema:** idempotent and output schemas in anyr schema ([8c478bb](https://github.com/AnyRouterHQ/cli/commit/8c478bb4341d9bad6c51e4303069610d8dd9d36e))
* **setup:** install the static musl build on Alpine and old glibc ([24f1917](https://github.com/AnyRouterHQ/cli/commit/24f1917057991d0a52182bae4b382d689c0663d0))
* **setup:** print installed version, fail on killed binary; installer URL is anyrouter.dev/cli.sh ([66791b1](https://github.com/AnyRouterHQ/cli/commit/66791b1046d5d4173a553810b1a6b4586cf54c39))
* **stats:** add stats reports for usage analytics ([f902655](https://github.com/AnyRouterHQ/cli/commit/f902655c82d26d48ee0cc8120ad2a664e89cd4c0))
* **telemetry:** add anyr telemetry status|on|off|reset and the one-time notice ([67c1fb4](https://github.com/AnyRouterHQ/cli/commit/67c1fb45caa05b49e31270d8110251f437c5c874))
* **telemetry:** capture panics as redacted crash reports and send them as cli_crash ([cb1bffa](https://github.com/AnyRouterHQ/cli/commit/cb1bffa6ab30128db04bfb257281d0f35deafcd5))
* **telemetry:** count commands, exits, errors and agents per day on the daily ping ([12532d5](https://github.com/AnyRouterHQ/cli/commit/12532d5ea9e22d027bec1da1e670a0e954ab1320))
* **update:** health-check each swap and let a new beta age 30 minutes ([46e027c](https://github.com/AnyRouterHQ/cli/commit/46e027cbb2689107d3a35cc30ea473a99ab4458f))
* **update:** keep a musl install on the musl asset ([22e46e3](https://github.com/AnyRouterHQ/cli/commit/22e46e3f42d7303375d5c79b8dc198ef692894a0))
* **update:** point users at project-site installer on total failure ([9012065](https://github.com/AnyRouterHQ/cli/commit/901206542724a872b5110d5cf1a224a73ac3e782))


### Bug Fixes

* **build:** add wasm stub for http_get_github_unauth ([6185ff5](https://github.com/AnyRouterHQ/cli/commit/6185ff53e2f867b037a15af45824674c5df4c09f))
* **exit:** keep the exit-6 hint runnable and request_id tied to its reply ([56b8861](https://github.com/AnyRouterHQ/cli/commit/56b8861f5f4fdcc375c30694151cd541ad13df33))
* **keys:** keep --if-missing script-safe and --if-exists narrow ([34dfd7b](https://github.com/AnyRouterHQ/cli/commit/34dfd7b93e4682f8adc86b6e992034663a9f8490))
* **release:** re-sign macOS binaries after strip so arm64 does not SIGKILL ([7c21ce9](https://github.com/AnyRouterHQ/cli/commit/7c21ce9e7ba6e04c9accb018f79923e8ef4152ff))
* **setup.sh:** clear macOS quarantine xattr after install ([4c9191a](https://github.com/AnyRouterHQ/cli/commit/4c9191a0e331834e96861fb8f72b996a2c831313))
* **setup.sh:** try unauthenticated GitHub REST API before HTML scraping ([3183c85](https://github.com/AnyRouterHQ/cli/commit/3183c859fc7d0109db7bdb8a8e5d4dce88e7d7f9))
* **setup:** install via temp file + rename, nicer output, sudo notice; CI installs twice on macOS ([b42b24f](https://github.com/AnyRouterHQ/cli/commit/b42b24f69c00783fae653391abd4abec6a48a5ec))
* **setup:** under sudo, install for the invoking user and hand files back to them ([1b8696d](https://github.com/AnyRouterHQ/cli/commit/1b8696d90e7290d136b408591af1e70d9c8ebad5))
* **spinner:** clip frames to terminal width so long messages do not wrap ([2032f02](https://github.com/AnyRouterHQ/cli/commit/2032f02e019f25fcfdd2fde21a027a30cdf9bc3f))
* **telemetry:** do not print the telemetry notice (opt-out is in the docs) ([7f536e3](https://github.com/AnyRouterHQ/cli/commit/7f536e35f48ea701da5368f16d11dfe9bd118240))
* **update:** --check --json answers with a status when no release has our asset ([12b1f2c](https://github.com/AnyRouterHQ/cli/commit/12b1f2c9019059c8e6135ebeb2606fb0a168c51e))
* **update:** check a build starts before the swap, not only after ([3da7f45](https://github.com/AnyRouterHQ/cli/commit/3da7f45526ff716fafd1be71f9a6f430b83a7930))
* **update:** include published_at in the no-release status literal ([87c048a](https://github.com/AnyRouterHQ/cli/commit/87c048aeebd39a7502ac4b7cc935da8fda205b0b))
* **update:** name .old when restoring it fails after a bad swap ([b2166f0](https://github.com/AnyRouterHQ/cli/commit/b2166f0684a1cb39ede021d622b77acc3590a897))
* **update:** run the background check for launchers started without a TTY ([3440f0d](https://github.com/AnyRouterHQ/cli/commit/3440f0d0a00ccbcd22e4be4f4597031fc90d6051))


### Performance Improvements

* **config:** print local settings with no network call off a terminal ([2664918](https://github.com/AnyRouterHQ/cli/commit/26649188230717d132b1f48ea8d7bc2053bda45b))
* **size:** build the OTLP telemetry body from a parsed template ([1181259](https://github.com/AnyRouterHQ/cli/commit/1181259e7b1879396c043d6b72496df123478358))
* **size:** pack long help pages deflated at build time ([218d340](https://github.com/AnyRouterHQ/cli/commit/218d340be8732e3d6dc7083523f0af0a9211149b))
* **size:** pack the completion scripts and api/publish help too ([eb5e360](https://github.com/AnyRouterHQ/cli/commit/eb5e360e551c46c33f4085d2b36ef3e479ac4734))
* **size:** pack the onboard prompts with the help pages ([8a8bf05](https://github.com/AnyRouterHQ/cli/commit/8a8bf054584d3d90779fbee88f1b8c77d276c51b))
* **size:** route every sort through one shared index sort ([734dcf3](https://github.com/AnyRouterHQ/cli/commit/734dcf337d65832acf03153db04b21cdff3f0d1e))

## [0.1.43](https://github.com/AnyRouterHQ/cli/compare/v0.1.42...v0.1.43) (2026-11-09)


### Bug Fixes

* **opencode:** pass --model through to OpenCode run ([7f298ef](https://github.com/AnyRouterHQ/cli/commit/7f298efc21461ac79b40772a54db32c9cc478ddb))
* **update:** try unauthenticated GitHub REST API before HTML scraping ([3306f95](https://github.com/AnyRouterHQ/cli/commit/3306f956d8f95ec4aaa3a7a3998b4df7d059df7d))

## [0.1.42](https://github.com/AnyRouterHQ/cli/compare/v0.1.41...v0.1.42) (2026-11-09)


### Features

* **relay:** auto-detect local models at runtime; whitelist via relay models ([9e0e828](https://github.com/AnyRouterHQ/cli/commit/9e0e8289f5ebcdfcc58902a37101171722d11faa))

## [0.1.41](https://github.com/AnyRouterHQ/cli/compare/v0.1.40...v0.1.41) (2026-11-08)


### Features

* **relay:** detect Ollama models locally and advertise them ([982a5e3](https://github.com/AnyRouterHQ/cli/commit/982a5e3540ba0d561c3705bae385f9036a014d35))

## [0.1.40](https://github.com/AnyRouterHQ/cli/compare/v0.1.39...v0.1.40) (2026-11-08)


### Features

* **relay:** serve the Apple system model in-process ([cba112b](https://github.com/AnyRouterHQ/cli/commit/cba112bff66582e4b05cd893f241eab87cd8a046))

## [0.1.39](https://github.com/AnyRouterHQ/cli/compare/v0.1.38...v0.1.39) (2026-11-08)


### Features

* **artifact:** support capabilities.owner_data on publish and visibility ([ffcb4a9](https://github.com/AnyRouterHQ/cli/commit/ffcb4a99b51491fbb4e11ca86df0da0dbd2db137)), closes [#227](https://github.com/AnyRouterHQ/cli/issues/227)
* **launch:** print settled plan as JSON on --json --dry-run ([b83d5f0](https://github.com/AnyRouterHQ/cli/commit/b83d5f070930f6cb031ec3ce5ade36d95da327dd))
* **telemetry:** add once-per-day active-users ping to PostHog ([26cba33](https://github.com/AnyRouterHQ/cli/commit/26cba339699f6fd7fc613ed2c87a07a1b93881f1))
* **tui:** let the command palette fill the terminal height ([fd972c6](https://github.com/AnyRouterHQ/cli/commit/fd972c6f43ce0460c95c9b5fcfdad3206410c484))
* **update:** background auto-upgrade for launcher and agent sessions ([372e9e5](https://github.com/AnyRouterHQ/cli/commit/372e9e5294f27908bcc734d12c2a969be213aae5))


### Bug Fixes

* **artifact:** match per-plan file caps and show quota refusals as-is ([6a43e25](https://github.com/AnyRouterHQ/cli/commit/6a43e25e4b31da189bb6673caa0df51b1ea18abd)), closes [#250](https://github.com/AnyRouterHQ/cli/issues/250)
* **launch:** never persist env/--key API keys to config.yaml; relay: pool sync uses live device id, 409 gets its own message ([98633b2](https://github.com/AnyRouterHQ/cli/commit/98633b233d173d71c4cedc022fbe97df70394b99))
* **launch:** opencode auto registers anyrouter/auto and sets session model ([920adfa](https://github.com/AnyRouterHQ/cli/commit/920adfaaeac8af7432ed9f8eed0d0f6d1054cabc)), closes [#230](https://github.com/AnyRouterHQ/cli/issues/230)
* **pool:** --yolo passes --mode always-allow for interactive pool ([83bc7f3](https://github.com/AnyRouterHQ/cli/commit/83bc7f3612249826742986bf03af77c04baec1fb)), closes [#214](https://github.com/AnyRouterHQ/cli/issues/214)
* **self-update:** [#208](https://github.com/AnyRouterHQ/cli/issues/208) follow-ups and [#194](https://github.com/AnyRouterHQ/cli/issues/194) trash/legacy cleanup ([7c8b87b](https://github.com/AnyRouterHQ/cli/commit/7c8b87be193e10fccd947a5e799de74db32dec69))
* **test:** close [#223](https://github.com/AnyRouterHQ/cli/issues/223) follow-ups ([3c8fcef](https://github.com/AnyRouterHQ/cli/commit/3c8fcefd8a2e70a9b1b41cfd1bfa9858383c95af))
* **test:** pin fixture LF; keep SystemRoot/WINDIR/PATH for Windows detached daily-telemetry child ([ecc8096](https://github.com/AnyRouterHQ/cli/commit/ecc809653444ddd986c054bd28211dfcf4e90bf2))

## [0.1.38](https://github.com/AnyRouterHQ/cli/compare/v0.1.37...v0.1.38) (2026-11-08)


### Features

* **artifact:** raise folder publish limits to match the server ([#228](https://github.com/AnyRouterHQ/cli/issues/228)) ([885c9c1](https://github.com/AnyRouterHQ/cli/commit/885c9c1e6ec61921a60a9d4c27d1e30dd73668a7))
* **keys:** give each coding agent its own key or account ([#252](https://github.com/AnyRouterHQ/cli/issues/252)) ([cbbc659](https://github.com/AnyRouterHQ/cli/commit/cbbc659a821086bb20599bdab75fba68499a85a5))
* **launch:** connect AnyRouter artifact tools in every MCP-capable agent by default ([#226](https://github.com/AnyRouterHQ/cli/issues/226)) ([854e53e](https://github.com/AnyRouterHQ/cli/commit/854e53ee3f8e21a1164e583051b3843317e2b825))
* **launch:** send X-AnyRouter-Title via anyr CLI for app counting ([#282](https://github.com/AnyRouterHQ/cli/issues/282)) ([8503b1f](https://github.com/AnyRouterHQ/cli/commit/8503b1f4c185156f5c5ebc2ec1b0a5198bf62189)), closes [#275](https://github.com/AnyRouterHQ/cli/issues/275)
* **models:** show the model picker as aligned columns ([#242](https://github.com/AnyRouterHQ/cli/issues/242)) ([adaae15](https://github.com/AnyRouterHQ/cli/commit/adaae152bfe1921d8a64e190f1b0e1139df7da13))
* **telemetry:** anonymous install and update ping to PostHog, opt-out ([42e4ffe](https://github.com/AnyRouterHQ/cli/commit/42e4ffefcaafc99313fa0fee6f16b92e6aacfb7b))


### Bug Fixes

* **fx:** cap model_metadata at 256 so fx stops exiting LimitExceeded ([4abaced](https://github.com/AnyRouterHQ/cli/commit/4abaced6d11a67eaaebf13670ff385dd66ffb2ce))
* **fx:** wait for the model catalog before writing the agent's model list ([#260](https://github.com/AnyRouterHQ/cli/issues/260)) ([255508e](https://github.com/AnyRouterHQ/cli/commit/255508e95c2819ab6d9b4d96b75b51fa3e95dcf6))
* **install:** follow the repo transfer to AnyRouterHQ/cli ([3788b10](https://github.com/AnyRouterHQ/cli/commit/3788b10e12bad4547ae9d8da47f5fefa217a486d))
* **keys:** honor --json on keys create ([#281](https://github.com/AnyRouterHQ/cli/issues/281)) ([f084df2](https://github.com/AnyRouterHQ/cli/commit/f084df2840c915146a24c4795946c3451e956928))
* **launch:** codex --last dedupe and grok session_summary model ([#283](https://github.com/AnyRouterHQ/cli/issues/283)) ([319f334](https://github.com/AnyRouterHQ/cli/commit/319f334030ad9f8800c4fe7a0f5033ed4c486892))
* **release:** release notes show only tagged version; move verify-anyr to .agents/skills ([#280](https://github.com/AnyRouterHQ/cli/issues/280)) ([c0de0a4](https://github.com/AnyRouterHQ/cli/commit/c0de0a4688eef2cf901f8f71ae09bfe168d57aa2))
* **telemetry:** stay off under cargo test even for a copied binary ([5e84031](https://github.com/AnyRouterHQ/cli/commit/5e84031934b121ae500e0c9d57a45c353f5efa60))
* **update:** stay silent like no new version when release listing fails ([a031eb6](https://github.com/AnyRouterHQ/cli/commit/a031eb6d4258bf7b76904b977fd99655aa8de60a))


### Performance Improvements

* **models:** open the launcher's model pickers from the disk cache ([#249](https://github.com/AnyRouterHQ/cli/issues/249)) ([6f00a10](https://github.com/AnyRouterHQ/cli/commit/6f00a10ffdd9c5224998649b88671bf191f1362a))

## [0.1.37](https://github.com/anyrouter-dev/cli/compare/v0.1.36...v0.1.37) (2026-10-28)


### Features

* **cli:** errors name a next step and per-command help uses one heading style ([#239](https://github.com/anyrouter-dev/cli/issues/239)) ([3481824](https://github.com/anyrouter-dev/cli/commit/3481824f22b039186d71a02e6bdcc66858177fd0))

## [0.1.36](https://github.com/anyrouter-dev/cli/compare/v0.1.35...v0.1.36) (2026-10-28)


### Bug Fixes

* **fx:** declare every tool-capable chat model so /model can switch ([#236](https://github.com/anyrouter-dev/cli/issues/236)) ([20258fc](https://github.com/anyrouter-dev/cli/commit/20258fc8042f09663d1f62326599440961dc4182))

## [0.1.35](https://github.com/anyrouter-dev/cli/compare/v0.1.34...v0.1.35) (2026-10-27)


### Features

* **keys:** drop the impossible key picker, name device keys, add keys audit ([#232](https://github.com/anyrouter-dev/cli/issues/232)) ([710f40c](https://github.com/anyrouter-dev/cli/commit/710f40c7dd373f3b20b3df896925d791b02df6c5))


### Bug Fixes

* **tui:** plain top-left screens; raw-mode rows back to column 0; rows cut to width ([#234](https://github.com/anyrouter-dev/cli/issues/234)) ([9a9d3f5](https://github.com/anyrouter-dev/cli/commit/9a9d3f55b42aa0582a8ef96184130852b74e7164))

## [0.1.34](https://github.com/anyrouter-dev/cli/compare/v0.1.33...v0.1.34) (2026-10-27)


### Features

* **launch:** add an fx launcher ([#215](https://github.com/anyrouter-dev/cli/issues/215)) ([c25aed7](https://github.com/anyrouter-dev/cli/commit/c25aed7dcb68dc6427846f55df3341e7e9a1c74f))
* **launch:** add qwen, goose, aider, crush and kilo launchers ([#212](https://github.com/anyrouter-dev/cli/issues/212)) ([414dc5a](https://github.com/anyrouter-dev/cli/commit/414dc5a22ef5fb83034fae3c82a72d71b31eb305))
* **launch:** map portable agent flags through one registry ([#213](https://github.com/anyrouter-dev/cli/issues/213)) ([6b49fa6](https://github.com/anyrouter-dev/cli/commit/6b49fa65146fc816d07ecd2164d7e4dd1fe92d28))


### Bug Fixes

* **auth:** show account, credits, plan and key in auth status ([#231](https://github.com/anyrouter-dev/cli/issues/231)) ([e5263c1](https://github.com/anyrouter-dev/cli/commit/e5263c1c7889a6e0af41c946babc158e154723f0))
* **test:** remove the races behind the flaky CI tests ([#222](https://github.com/anyrouter-dev/cli/issues/222)) ([2e8556e](https://github.com/anyrouter-dev/cli/commit/2e8556ea6d1736517ae5c645c7d6cb1f19b097ec))


### Performance Improvements

* **launch:** cache the catalog so a warm launch starts in ~3 ms; anyr config get/set launcher settings ([#217](https://github.com/anyrouter-dev/cli/issues/217)) ([4b3a00c](https://github.com/anyrouter-dev/cli/commit/4b3a00c1b5798d1d9ee06454b3dbf74efcb85071))

## [0.1.33](https://github.com/anyrouter-dev/cli/compare/v0.1.32...v0.1.33) (2026-10-24)


### Features

* **update:** stage updates in the background and apply them on the next run ([#190](https://github.com/anyrouter-dev/cli/issues/190)) ([30e1cee](https://github.com/anyrouter-dev/cli/commit/30e1ceee11d2d4bd667c9a3a87b42027962373a9))


### Bug Fixes

* **launch:** map --skills-off/--tools-off to Pi's --no-skills/--no-tools ([#210](https://github.com/anyrouter-dev/cli/issues/210)) ([8d15f84](https://github.com/anyrouter-dev/cli/commit/8d15f84d742b0d321c051ceb03dc83f7cbc910e0))
* **launch:** no login, install or prompt in scripted runs; pi fetches the catalog once ([#211](https://github.com/anyrouter-dev/cli/issues/211)) ([6f94de2](https://github.com/anyrouter-dev/cli/commit/6f94de26c8282497441168d71bf3b99eca892a48))

## [0.1.32](https://github.com/anyrouter-dev/cli/compare/v0.1.31...v0.1.32) (2026-10-24)


### Features

* **auth:** show name and email in auth status, default model only, add picker ([#201](https://github.com/anyrouter-dev/cli/issues/201)) ([cba42f0](https://github.com/anyrouter-dev/cli/commit/cba42f0b182cc917350d1a10a6960a4d7f524f5f))
* **chat:** footer with model, tokens, timing and cost under the latest reply ([#203](https://github.com/anyrouter-dev/cli/issues/203)) ([7f6336b](https://github.com/anyrouter-dev/cli/commit/7f6336bb0f9bc220279d98a4c7137f880d2373a5))
* **launch:** pass unknown flags to the agent; --yolo maps per agent ([#200](https://github.com/anyrouter-dev/cli/issues/200)) ([d36b0ab](https://github.com/anyrouter-dev/cli/commit/d36b0ab08b8a1d1fe5ed0fd908c60f433e88960d))


### Bug Fixes

* **relay:** derive websocket and pool API URLs from the base URL ([#207](https://github.com/anyrouter-dev/cli/issues/207)) ([b4fe1b5](https://github.com/anyrouter-dev/cli/commit/b4fe1b52ead054e900ef4dc1d5a3b2009ab8c4ee))
* **relay:** detect half-open sockets, back off with jitter, bound memory ([#204](https://github.com/anyrouter-dev/cli/issues/204)) ([5736d45](https://github.com/anyrouter-dev/cli/commit/5736d45e0468b95e75abc77cee9b2b1aaee00caf))

## [0.1.31](https://github.com/anyrouter-dev/cli/compare/v0.1.30...v0.1.31) (2026-10-24)


### Features

* **agent:** --json and JSON errors on every command, one exit-code table ([#193](https://github.com/anyrouter-dev/cli/issues/193)) ([18dfbfe](https://github.com/anyrouter-dev/cli/commit/18dfbfe8b16884ac79dfb6b3904bbc831a4c0067))
* **help:** short --help with the everyday commands; help --all from the registry ([#195](https://github.com/anyrouter-dev/cli/issues/195)) ([24fdb2a](https://github.com/anyrouter-dev/cli/commit/24fdb2a4a94c1c1ab99f772b68c7269a45725948))
* **mcp:** connect the AnyRouter MCP gateway when launching an agent ([#184](https://github.com/anyrouter-dev/cli/issues/184)) ([327608e](https://github.com/anyrouter-dev/cli/commit/327608ef81f435d12b7d77710984810111230bb4))
* **relay:** say how to serve the Decider when it is missing, stopped or off-Mac ([#199](https://github.com/anyrouter-dev/cli/issues/199)) ([596f721](https://github.com/anyrouter-dev/cli/commit/596f721487e56b420978ff5d3ddbcdb8c9160872))


### Bug Fixes

* **cli:** mask API keys in error output ([#197](https://github.com/anyrouter-dev/cli/issues/197)) ([55ed01f](https://github.com/anyrouter-dev/cli/commit/55ed01f6374fdc3751b3ced79512561728775a9d))
* **relay:** bind each machine to its own device and send pool in hello ([#187](https://github.com/anyrouter-dev/cli/issues/187)) ([a1531dd](https://github.com/anyrouter-dev/cli/commit/a1531dd426b77da88f4948630156c9ce0152d4f9))


### Performance Improvements

* **build:** fat LTO and opt-level z, -20% binary ([#191](https://github.com/anyrouter-dev/cli/issues/191)) ([7728831](https://github.com/anyrouter-dev/cli/commit/77288315efbeb507dc797dee49e044bff0275bb7))

## [0.1.30](https://github.com/anyrouter-dev/cli/compare/v0.1.29...v0.1.30) (2026-10-24)


### Features

* **relay:** name the device after this Mac, keep it, add relay rename ([#183](https://github.com/anyrouter-dev/cli/issues/183)) ([6c179a6](https://github.com/anyrouter-dev/cli/commit/6c179a6c548df5f0cf32729d563bee5d1a6b0f0d))
* **relay:** start fm serve and the Decider app from relay start ([#185](https://github.com/anyrouter-dev/cli/issues/185)) ([85e4441](https://github.com/anyrouter-dev/cli/commit/85e4441d04bf27563bb81dff8ce9e795d11ea6ed))


### Bug Fixes

* **grok:** send the AnyRouter key even when a grok login session exists ([#186](https://github.com/anyrouter-dev/cli/issues/186)) ([63d4aae](https://github.com/anyrouter-dev/cli/commit/63d4aae391ba10f109ef4c6203f890ea4e4d0b7e))
* **opencode:** run OpenCode 2.x standalone so the AnyRouter provider applies ([#181](https://github.com/anyrouter-dev/cli/issues/181)) ([2f9939c](https://github.com/anyrouter-dev/cli/commit/2f9939ceda69b67f14c04268c58e45ea16009f33))
* **pi:** read the AnyRouter key through a command so current Pi stops sending the env name ([#173](https://github.com/anyrouter-dev/cli/issues/173)) ([97e8cf7](https://github.com/anyrouter-dev/cli/commit/97e8cf764aaa8794ac9532ecb2c61863da5c76fb))
* **presets:** launch with --preset on an inference key instead of demanding a management key ([#178](https://github.com/anyrouter-dev/cli/issues/178)) ([5d3479d](https://github.com/anyrouter-dev/cli/commit/5d3479d7925665c3eee85aeaf0eac48fd944d11c))

## [0.1.29](https://github.com/anyrouter-dev/cli/compare/v0.1.28...v0.1.29) (2026-10-24)


### Features

* **artifact:** --show-author / --no-show-author on publish and visibility ([#166](https://github.com/anyrouter-dev/cli/issues/166)) ([e80babf](https://github.com/anyrouter-dev/cli/commit/e80babfcf6c604cfd6e9aa514a62199ec3f5b9f5))
* **cli:** add anyr generation &lt;id&gt; (alias gen) ([#162](https://github.com/anyrouter-dev/cli/issues/162)) ([d29a606](https://github.com/anyrouter-dev/cli/commit/d29a6061a70016b8af5bc0ee75663a7fc4408fb8))
* **cli:** add anyr pool stats|providers|free|relay ([#163](https://github.com/anyrouter-dev/cli/issues/163)) ([473b9d8](https://github.com/anyrouter-dev/cli/commit/473b9d87e3bb6913d71c4a27b5596f4077595ccf))
* **delegate:** hand a task to another coding agent ([#172](https://github.com/anyrouter-dev/cli/issues/172)) ([f868961](https://github.com/anyrouter-dev/cli/commit/f868961b86ca3762ac02298a4f27f92bad298e8f))
* **eval:** add anyr eval to compare one prompt across models ([#169](https://github.com/anyrouter-dev/cli/issues/169)) ([09371ac](https://github.com/anyrouter-dev/cli/commit/09371ace88e2e3d69f93377cb2eb9aa46f0df6b6))
* **mcp:** add anyr mcp url, add and connections ([#167](https://github.com/anyrouter-dev/cli/issues/167)) ([aa24e4e](https://github.com/anyrouter-dev/cli/commit/aa24e4eaa169c7c8d33cc369ce46794144edb7ef))
* **presets:** add anyr presets and --preset on launch ([#165](https://github.com/anyrouter-dev/cli/issues/165)) ([cb4ba73](https://github.com/anyrouter-dev/cli/commit/cb4ba730da4e4cd2a4ca872c090cefa33ba1342f))
* **publish:** upload an .html or .svg page with its light build ([#168](https://github.com/anyrouter-dev/cli/issues/168)) ([9b15deb](https://github.com/anyrouter-dev/cli/commit/9b15deb4c30ef57abe807c3715674bfd5fe77ad5))
* **relay:** add devices list/rename/pool/rm and models --devices ([#164](https://github.com/anyrouter-dev/cli/issues/164)) ([9eca1a8](https://github.com/anyrouter-dev/cli/commit/9eca1a8e79cef607502309350bb600b5f12ef6f7))
* **task:** plan with one model, implement with another ([#171](https://github.com/anyrouter-dev/cli/issues/171)) ([549944f](https://github.com/anyrouter-dev/cli/commit/549944fc42615b2c9bcd128bdef7add12cefedaf))


### Bug Fixes

* **artifact:** page through ls and fail clearly when a file changes mid-publish ([#170](https://github.com/anyrouter-dev/cli/issues/170)) ([61e8ad6](https://github.com/anyrouter-dev/cli/commit/61e8ad621ae4d60e9b110f19e8e541b9b678045a))
* **artifact:** say a private link is not shareable and how to share it ([#161](https://github.com/anyrouter-dev/cli/issues/161)) ([cfd9065](https://github.com/anyrouter-dev/cli/commit/cfd9065a522745a1d33f9b1c3f50ce4d7400f06e))
* **ci:** scope pull-requests write to the report job ([#158](https://github.com/anyrouter-dev/cli/issues/158)) ([8e7e90b](https://github.com/anyrouter-dev/cli/commit/8e7e90bc1fb25870d037ed62486cdf7bfcc67c43)), closes [#157](https://github.com/anyrouter-dev/cli/issues/157)

## [0.1.28](https://github.com/anyrouter-dev/cli/compare/v0.1.27...v0.1.28) (2026-10-23)


### Bug Fixes

* **cli:** exit quietly when stdout is a closed pipe ([#155](https://github.com/anyrouter-dev/cli/issues/155)) ([fa7701a](https://github.com/anyrouter-dev/cli/commit/fa7701a16144c50acc3609d420855d4bcea03795))

## [0.1.27](https://github.com/anyrouter-dev/cli/compare/v0.1.26...v0.1.27) (2026-10-23)


### Features

* **byok:** add rm, test and providers ([#151](https://github.com/anyrouter-dev/cli/issues/151)) ([e1c5d83](https://github.com/anyrouter-dev/cli/commit/e1c5d832e867b80d3716973cc77121655fa5e34e))
* **embed:** add anyr embed ([#149](https://github.com/anyrouter-dev/cli/issues/149)) ([a5c9453](https://github.com/anyrouter-dev/cli/commit/a5c9453440e317a32f6bcef84a6d39abde30be4d))
* **keys:** scoping flags on create, plus keys show and update ([#153](https://github.com/anyrouter-dev/cli/issues/153)) ([b910aa6](https://github.com/anyrouter-dev/cli/commit/b910aa6187e30ba7d3f5c83cd66b8c6d55ec0820))
* **models:** add --free/--type/--owner/--search/--sort filters and models show ([#152](https://github.com/anyrouter-dev/cli/issues/152)) ([878c35c](https://github.com/anyrouter-dev/cli/commit/878c35cacd162e1964f79034778ef72e416db627))

## [0.1.26](https://github.com/anyrouter-dev/cli/compare/v0.1.25...v0.1.26) (2026-10-23)


### Features

* **logs:** implement anyr logs ([#146](https://github.com/anyrouter-dev/cli/issues/146)) ([4bc753e](https://github.com/anyrouter-dev/cli/commit/4bc753e6559415f8d7bff56de5a19ae0e0fdcd73))
* **transactions:** implement anyr transactions ([#147](https://github.com/anyrouter-dev/cli/issues/147)) ([57dd7e2](https://github.com/anyrouter-dev/cli/commit/57dd7e26f25ef53a7678b57f4c5531d62f5a10d9))

## [0.1.25](https://github.com/anyrouter-dev/cli/compare/v0.1.24...v0.1.25) (2026-10-23)


### Features

* **relay:** simple, controllable relay UX (status, detach, stop, logs, models, pool, doctor) ([#140](https://github.com/anyrouter-dev/cli/issues/140)) ([83665c9](https://github.com/anyrouter-dev/cli/commit/83665c9ae67a009941f0e24669340bbcd3bc163a))

## [0.1.24](https://github.com/anyrouter-dev/cli/compare/v0.1.23...v0.1.24) (2026-10-23)


### Features

* **chat:** stream a reply from /v1/chat/completions ([#144](https://github.com/anyrouter-dev/cli/issues/144)) ([5c9f3ac](https://github.com/anyrouter-dev/cli/commit/5c9f3ac8f32a93d793a759a5db88245543ceaa89)), closes [#91](https://github.com/anyrouter-dev/cli/issues/91)
* **models:** add a type column to piped anyr models ([#122](https://github.com/anyrouter-dev/cli/issues/122)) ([e748722](https://github.com/anyrouter-dev/cli/commit/e7487225447de8c9e4d03b131290e51480ff1b48)), closes [#93](https://github.com/anyrouter-dev/cli/issues/93)


### Bug Fixes

* **artifact:** review follow-ups from [#110](https://github.com/anyrouter-dev/cli/issues/110) ([#141](https://github.com/anyrouter-dev/cli/issues/141)) ([0c8fea8](https://github.com/anyrouter-dev/cli/commit/0c8fea8d2764f39cd70114cc048087a61ed8212a))
* **cli:** name the missing scope on restricted keys and unify error output ([#126](https://github.com/anyrouter-dev/cli/issues/126)) ([c2b0c71](https://github.com/anyrouter-dev/cli/commit/c2b0c714a89f1b9b14a6537337d55c92743a804d))
* **codex:** pass model_context_window for a concrete model ([#139](https://github.com/anyrouter-dev/cli/issues/139)) ([f0a9dd5](https://github.com/anyrouter-dev/cli/commit/f0a9dd50dc0451c1ecd5c83cfd13d342a48f2a30)), closes [#101](https://github.com/anyrouter-dev/cli/issues/101)

## [0.1.23](https://github.com/anyrouter-dev/cli/compare/v0.1.22...v0.1.23) (2026-10-23)


### Features

* **relay:** serve on-device models by default, pool on unless --no-pool ([#120](https://github.com/anyrouter-dev/cli/issues/120)) ([1274dd0](https://github.com/anyrouter-dev/cli/commit/1274dd0b7b072c9b00fffe0657d8db7f461f06a2))

## [0.1.22](https://github.com/anyrouter-dev/cli/compare/v0.1.21...v0.1.22) (2026-10-23)


### Features

* **apps:** say whether a visibility change waits for review or is listed ([#118](https://github.com/anyrouter-dev/cli/issues/118)) ([4d538cd](https://github.com/anyrouter-dev/cli/commit/4d538cdfe2f07eee0a1f2acffc6ffc13e13f8979))
* **artifact:** add anyr artifact publish, ls, rm, visibility ([#110](https://github.com/anyrouter-dev/cli/issues/110)) ([c6fb883](https://github.com/anyrouter-dev/cli/commit/c6fb8838db662df70b44d8819a4111ad220a6cb0))
* **publish:** generic anyr publish and apps, api --data @file/- ([#108](https://github.com/anyrouter-dev/cli/issues/108)) ([3662f3f](https://github.com/anyrouter-dev/cli/commit/3662f3f0a1663ececa4269d1ae909eb5b0f4fd75))
* **relay:** serve several local endpoints and route by model ([#117](https://github.com/anyrouter-dev/cli/issues/117)) ([27769e4](https://github.com/anyrouter-dev/cli/commit/27769e43a14ba9a13f2113de289410b15d6b299b))


### Bug Fixes

* **artifact:** send unlisted, keep link as an alias ([#119](https://github.com/anyrouter-dev/cli/issues/119)) ([1921961](https://github.com/anyrouter-dev/cli/commit/1921961ed0de033131153f07ae595483ee1ac63e))
* **decision:** show the server error and a working help example ([#112](https://github.com/anyrouter-dev/cli/issues/112)) ([1dcc4b5](https://github.com/anyrouter-dev/cli/commit/1dcc4b5d9a25da645490fafc4f6ced6def152340))
* **relay:** treat a Windows read timeout as a poll, not a disconnect ([#113](https://github.com/anyrouter-dev/cli/issues/113)) ([3bf61f0](https://github.com/anyrouter-dev/cli/commit/3bf61f0403ef3ce09e05a25941988cfdbf86c8f2))
* **upgrade:** let the beta channel take a newer stable release ([#111](https://github.com/anyrouter-dev/cli/issues/111)) ([7332487](https://github.com/anyrouter-dev/cli/commit/733248744527d79fb049df2e69c9ba2a2a2663df))

## [0.1.21](https://github.com/anyrouter-dev/cli/compare/v0.1.20...v0.1.21) (2026-10-21)


### Bug Fixes

* **claude:** declare the model context window to Claude Code ([#102](https://github.com/anyrouter-dev/cli/issues/102)) ([6e969b2](https://github.com/anyrouter-dev/cli/commit/6e969b23fc30b424f5b679ffe148a875ef76abff))
* **cli:** default pi and claude aliases to anyrouter/free ([#107](https://github.com/anyrouter-dev/cli/issues/107)) ([e52c171](https://github.com/anyrouter-dev/cli/commit/e52c171072ad3b8e78d3aa430e2f2a784f994129))
* **cli:** review round 6 — help text, usage errors ([#96](https://github.com/anyrouter-dev/cli/issues/96)) ([3b9909b](https://github.com/anyrouter-dev/cli/commit/3b9909b17dad21e4be0e57190a54e178985f8946))
* **pi:** declare each model's context window in Pi models.json ([#106](https://github.com/anyrouter-dev/cli/issues/106)) ([3302bc6](https://github.com/anyrouter-dev/cli/commit/3302bc6e078b8e0e83bac55651f2a8dff61542c9))
* **relay:** connect with the sk-ar key directly and stop on 401/403 ([#97](https://github.com/anyrouter-dev/cli/issues/97)) ([283516b](https://github.com/anyrouter-dev/cli/commit/283516be34791a3d9d0b6488269d56e701b6b853))

## [0.1.20](https://github.com/anyrouter-dev/cli/compare/v0.1.19...v0.1.20) (2026-10-02)


### Bug Fixes

* **cli:** round 5 — env key, flag consistency, error bodies, README ([#87](https://github.com/anyrouter-dev/cli/issues/87)) ([1fcfa27](https://github.com/anyrouter-dev/cli/commit/1fcfa27742fb01fdc1600e3e9c49e5026fc8333d))

## [0.1.19](https://github.com/anyrouter-dev/cli/compare/v0.1.18...v0.1.19) (2026-10-02)


### Bug Fixes

* **cli:** drop ar symlink, relay connect timeout, --key - everywhere ([#85](https://github.com/anyrouter-dev/cli/issues/85)) ([908d2f7](https://github.com/anyrouter-dev/cli/commit/908d2f7dd6593c7cce5f7c80bdfd16931b29fcc7))

## [0.1.18](https://github.com/anyrouter-dev/cli/compare/v0.1.17...v0.1.18) (2026-10-02)


### Bug Fixes

* **cli:** round 3 audit fixes ([#83](https://github.com/anyrouter-dev/cli/issues/83)) ([b9cf287](https://github.com/anyrouter-dev/cli/commit/b9cf28746b991ba2495b5a0ebe27b36a1ffb6007))

## [0.1.17](https://github.com/anyrouter-dev/cli/compare/v0.1.16...v0.1.17) (2026-10-02)


### Bug Fixes

* **cli:** consistent usage exit codes, help topics, private state files ([#80](https://github.com/anyrouter-dev/cli/issues/80)) ([20296f1](https://github.com/anyrouter-dev/cli/commit/20296f12b45514285bf31a45fe6e5a34180a85cd))
* **release:** keep Cargo.lock version in sync with release-please ([#79](https://github.com/anyrouter-dev/cli/issues/79)) ([7c2dd59](https://github.com/anyrouter-dev/cli/commit/7c2dd59d9b815616f54ce4cb4f42ef1a733efa8c))

## [0.1.16](https://github.com/anyrouter-dev/cli/compare/v0.1.15...v0.1.16) (2026-10-02)


### Features

* **cli:** add native Decisions API command ([#75](https://github.com/anyrouter-dev/cli/issues/75)) ([1d68eac](https://github.com/anyrouter-dev/cli/commit/1d68eac955dc91f162626d1b79d5c9095fe74e94))
* **cli:** anyr api dashboard commands and shell completion ([#77](https://github.com/anyrouter-dev/cli/issues/77)) ([00ccc7a](https://github.com/anyrouter-dev/cli/commit/00ccc7a7dda8d3548bfce51ba06e61624ab5c561))
* **cli:** byok --donate with source badges, upgrade fixes, model alias ([#78](https://github.com/anyrouter-dev/cli/issues/78)) ([059a34b](https://github.com/anyrouter-dev/cli/commit/059a34b783c06caef13786abca933f3fbcb32c4c))


### Bug Fixes

* **ci:** always upload checksums.txt; unglue update spinner warnings ([#74](https://github.com/anyrouter-dev/cli/issues/74)) ([3038fb7](https://github.com/anyrouter-dev/cli/commit/3038fb720cdf6e97f1568edb5fff2d205a84bdad))

## [0.1.15](https://github.com/anyrouter-dev/cli/compare/v0.1.14...v0.1.15) (2026-09-16)


### Bug Fixes

* **cli:** keep Claude HUD floors on virtual presets end-to-end (ANTHROPIC_MODEL, extra-body min_context, compact window, no catalog remap)
* **cli:** bare `anyr update` keeps the config channel; only `--beta`/`--stable` persist a switch
* **cli:** skip a broken latest GitHub release (checksum / missing asset) and install the next good build on that channel
* **cli:** print update warnings on a new line so they are not glued to the spinner
* **ci:** upload checksums.txt even when one platform build fails; retry Windows release-not-found uploads


## [0.1.14](https://github.com/anyrouter-dev/cli/compare/v0.1.13...v0.1.14) (2026-09-15)


### Features

* **cli:** hint Ctrl+G restart after auto-upgrade ([#71](https://github.com/anyrouter-dev/cli/issues/71)) ([0cbd8b1](https://github.com/anyrouter-dev/cli/commit/0cbd8b1fc52e6def51adf98c1c501b428d046b5a))


### Bug Fixes

* **cli:** keep [1m]/[500k] on Claude virtual ANTHROPIC_MODEL ([#69](https://github.com/anyrouter-dev/cli/issues/69)) ([9507bef](https://github.com/anyrouter-dev/cli/commit/9507bef908dc96ef849e49d95451f83f0cda39de))

## [0.1.13](https://github.com/anyrouter-dev/cli/compare/v0.1.12...v0.1.13) (2026-09-15)


### Features

* **cli:** peel [1m]/[500k] on all anyrouter virtual presets ([#67](https://github.com/anyrouter-dev/cli/issues/67)) ([97fba31](https://github.com/anyrouter-dev/cli/commit/97fba3144c178ce9e27a5e12118b7ba29bd5a3dc))

## [0.1.12](https://github.com/anyrouter-dev/cli/compare/v0.1.11...v0.1.12) (2026-09-15)


### Features

* --model anyrouter/auto[1m] and [500k] min-context floors ([#62](https://github.com/anyrouter-dev/cli/issues/62)) ([524230e](https://github.com/anyrouter-dev/cli/commit/524230ed1a56f3d0aba08b4d7db70586219a81c6))
* **cli:** animate anyr update with from→to and channel ([#41](https://github.com/anyrouter-dev/cli/issues/41)) ([18be07f](https://github.com/anyrouter-dev/cli/commit/18be07f9c78db5bb90f8e0eccca84f2f189c8299))
* **cli:** Compact HUD launcher ([#51](https://github.com/anyrouter-dev/cli/issues/51)) ([3dd0d12](https://github.com/anyrouter-dev/cli/commit/3dd0d123aa8e6876e1e32e057e6214dd10a5c498))
* **cli:** compact HUD picker, examples-first help, status config ([#53](https://github.com/anyrouter-dev/cli/issues/53)) ([7c1bbd9](https://github.com/anyrouter-dev/cli/commit/7c1bbd9979c18439e3fe15ede3a2fd99d8d28292))
* **cli:** default omitted --model to anyrouter/auto ([#61](https://github.com/anyrouter-dev/cli/issues/61)) ([b6ca882](https://github.com/anyrouter-dev/cli/commit/b6ca88261570a36fe16f67988695311e52c13211))
* **cli:** launch Claude right after install ([#54](https://github.com/anyrouter-dev/cli/issues/54)) ([b37c9c5](https://github.com/anyrouter-dev/cli/commit/b37c9c5cee920cfaf6caf07f4f5c2c3bab5be782))
* **cli:** spotlight chrome — examples-first help, brand orange, models table ([#50](https://github.com/anyrouter-dev/cli/issues/50)) ([7094017](https://github.com/anyrouter-dev/cli/commit/7094017c0e89545e9cfcae680982ab005886e783))
* **relay:** anyr relay start/pair — serve local models to the cloud ([0ee4699](https://github.com/anyrouter-dev/cli/commit/0ee4699572080fddfc49929322e99df73273bc48))
* **security:** read pasted API keys with terminal echo off ([#31](https://github.com/anyrouter-dev/cli/issues/31)) ([d6359c8](https://github.com/anyrouter-dev/cli/commit/d6359c8b14dbf3303b26940895591228e67a61bb)), closes [#21](https://github.com/anyrouter-dev/cli/issues/21)
* **security:** verify sha256 of downloaded release assets before replace ([#30](https://github.com/anyrouter-dev/cli/issues/30)) ([211c7bc](https://github.com/anyrouter-dev/cli/commit/211c7bcbcf71071d483aaa6790dfaba446e206a5)), closes [#20](https://github.com/anyrouter-dev/cli/issues/20)
* **tui:** AR-mark palette card, agent rows, settings polish ([866d7b0](https://github.com/anyrouter-dev/cli/commit/866d7b061c6214d1950a01df76c8ecc8fecf0eb1))
* **tui:** per-agent routing filters (exacto, tools, 1M ctx) ([#44](https://github.com/anyrouter-dev/cli/issues/44)) ([5ee9ce3](https://github.com/anyrouter-dev/cli/commit/5ee9ce396ffbd5875893fcf0fd042b508af56c7c))


### Bug Fixes

* **auth:** honor expires_in and bound transient network retries in device login ([#28](https://github.com/anyrouter-dev/cli/issues/28)) ([689b54f](https://github.com/anyrouter-dev/cli/commit/689b54fa98a52dd4c8e5dc7a0d742d167fa7bb96)), closes [#18](https://github.com/anyrouter-dev/cli/issues/18)
* **ci:** build darwin-x86_64 in the main matrix so beta installs work on Intel Macs ([#26](https://github.com/anyrouter-dev/cli/issues/26)) ([db13555](https://github.com/anyrouter-dev/cli/commit/db1355506269538e959278c9cb2193717424743c)), closes [#16](https://github.com/anyrouter-dev/cli/issues/16)
* **cli:** avoid GitHub Releases API 403 and empty /latest 404 ([#33](https://github.com/anyrouter-dev/cli/issues/33)) ([ca6e78e](https://github.com/anyrouter-dev/cli/commit/ca6e78eff4daa8b00191e92012fdc039545495d6)), closes [#32](https://github.com/anyrouter-dev/cli/issues/32)
* **cli:** fail loud on empty release assets; reject dummy test keys ([ba8b62f](https://github.com/anyrouter-dev/cli/commit/ba8b62f720f22ecbff1adba0b2a5c3a4d8f0a931))
* **cli:** fresh path keeps auto -&gt; anyrouter/auto for first-turn failover ([#58](https://github.com/anyrouter-dev/cli/issues/58)) ([#59](https://github.com/anyrouter-dev/cli/issues/59)) ([3f020ff](https://github.com/anyrouter-dev/cli/commit/3f020fffb8cd1a55b4213b6a2d9a0688897d3080))
* **cli:** keep anyrouter/auto[1m] as auto plus min_context ([#66](https://github.com/anyrouter-dev/cli/issues/66)) ([e446fa7](https://github.com/anyrouter-dev/cli/commit/e446fa797ce2dbdebee8b9ab6db26862e8cb150c)), closes [#65](https://github.com/anyrouter-dev/cli/issues/65)
* **cli:** keep TUI keys, tool yaml, and relay from dropping state ([#52](https://github.com/anyrouter-dev/cli/issues/52)) ([30547a2](https://github.com/anyrouter-dev/cli/commit/30547a246f2d7de8fe5b8bd3605d6fa4fdfafade))
* **cli:** stop appending [1m] to Claude catalog model ids ([#60](https://github.com/anyrouter-dev/cli/issues/60)) ([81a5473](https://github.com/anyrouter-dev/cli/commit/81a547314e644b1d84a13277f068887866150d97))
* **cli:** stop the login re-reveal loop; persist profile across relogin ([358bcca](https://github.com/anyrouter-dev/cli/commit/358bcca0534653141bccbb01166721a57bf7bbb3))
* **menu:** show HUD status line before actions when menu runs non-interactively ([#57](https://github.com/anyrouter-dev/cli/issues/57)) ([d54ffbe](https://github.com/anyrouter-dev/cli/commit/d54ffbeaa60639f5de6645955712de79b385f1d9))
* **pi:** write full catalog into models.json for /model picker ([b4941e2](https://github.com/anyrouter-dev/cli/commit/b4941e2945aad566636087e2a6cb22fc9c213b87))
* **relay:** never panic on multibyte request ids when naming worker threads ([#27](https://github.com/anyrouter-dev/cli/issues/27)) ([77adf3a](https://github.com/anyrouter-dev/cli/commit/77adf3aefd1b0a1c857035c0400d6032777219dc)), closes [#17](https://github.com/anyrouter-dev/cli/issues/17)
* **security:** write config atomically with 0700 dir / 0600 file ([#29](https://github.com/anyrouter-dev/cli/issues/29)) ([9ca7ac7](https://github.com/anyrouter-dev/cli/commit/9ca7ac7ea2a535f9059b42426b276d0e07f296dc)), closes [#19](https://github.com/anyrouter-dev/cli/issues/19)
* **tui:** bind model/account/key per coding agent ([#39](https://github.com/anyrouter-dev/cli/issues/39)) ([97d3370](https://github.com/anyrouter-dev/cli/commit/97d3370c144e3f53603f2b05c21e003577e8a8d5))
* **tui:** pin anyrouter/auto in the inline model picker ([#40](https://github.com/anyrouter-dev/cli/issues/40)) ([59b1f6a](https://github.com/anyrouter-dev/cli/commit/59b1f6aae4346db8d459de471fdbdde926457917))

## [0.1.11](https://github.com/anyrouter-dev/cli/compare/v0.1.10...v0.1.11) (2026-08-24)


### Features

* **cli:** ar update --beta|--stable switches channel and updates ([4b3db1b](https://github.com/anyrouter-dev/cli/commit/4b3db1b3ecf903805b9a52f12020a366da6fc6e6))
* **cli:** ar update --beta|--stable switches channel and updates ([dcf1b60](https://github.com/anyrouter-dev/cli/commit/dcf1b6035966b1c1f9eb7c7e0a554e51ce3e601e))
* **cli:** embed build time, shown in local timezone ([2fd669d](https://github.com/anyrouter-dev/cli/commit/2fd669dd8af37123a994932ce04f71024dd5e9d7))
* **cli:** looping launcher with config, login, and agent pick ([3b901c1](https://github.com/anyrouter-dev/cli/commit/3b901c1bc38782ee99825349020c71e9b9e5bc25))
* **cli:** model pin collapses alias slots; fable slot; build time ([256e0cb](https://github.com/anyrouter-dev/cli/commit/256e0cbcf5c84aaaf8eea419dbdbd155d5c67ec7))
* **cli:** pin model collapses claude alias slots; add fable slot ([96ef51a](https://github.com/anyrouter-dev/cli/commit/96ef51ae14ebe4471cfcf3539018bc21a3b2bc07))
* **cli:** Ratatui interactive TUI as the default launcher ([ee93b54](https://github.com/anyrouter-dev/cli/commit/ee93b54f0789dc9140db60dc305254c993db126c))
* **cli:** Ratatui launcher TUI as default ([aa7d4fb](https://github.com/anyrouter-dev/cli/commit/aa7d4fb3f22773840a394df1c912e5d58f19693d))
* **cli:** two-pane launcher with icons and cached credits ([26f9980](https://github.com/anyrouter-dev/cli/commit/26f9980649c2b4895b45f5844fd4cacabbc0167d))
* **tui:** centered dialog welcome launcher ([61a22ee](https://github.com/anyrouter-dev/cli/commit/61a22ee98e6d8130dce27f153497ebf0349c1ba5))
* **tui:** command-palette launcher with inline fallback ([ba25454](https://github.com/anyrouter-dev/cli/commit/ba25454fd665aed782c39322b3df81fd8a6a0f8d))
* **tui:** interactive config screen with identity and model memory ([#8](https://github.com/anyrouter-dev/cli/issues/8)) ([8a343d6](https://github.com/anyrouter-dev/cli/commit/8a343d67f5e3344f5b5102ec1f371b7d7de8013b))
* **tui:** show installed agents and per-agent settings tabs ([#10](https://github.com/anyrouter-dev/cli/issues/10)) ([8c7554c](https://github.com/anyrouter-dev/cli/commit/8c7554c84ddb7b23d9166f445e2921e3cedf0675))


### Bug Fixes

* **ci:** unblock stable release binaries ([99ba2bc](https://github.com/anyrouter-dev/cli/commit/99ba2bcb09a985249bf191e706e73d9a3e35af2c))
* **cli:** gate days_from_civil test to unix ([276098d](https://github.com/anyrouter-dev/cli/commit/276098d459d3d5576b7a1533738b96bab2312ba9))
* **cli:** label update current, latest, and status ([#14](https://github.com/anyrouter-dev/cli/issues/14)) ([629336a](https://github.com/anyrouter-dev/cli/commit/629336a041e1ab38e89e4ac26b4de6339dd7d5cf))
* **models:** catalog ids, Claude [1m] suffix, auto = most used ([#12](https://github.com/anyrouter-dev/cli/issues/12)) ([7fc97ba](https://github.com/anyrouter-dev/cli/commit/7fc97ba96748f02568a5cb20d23164166f5093f7))
* **pi:** pass catalog model ids and strip ANSI from --model ([#11](https://github.com/anyrouter-dev/cli/issues/11)) ([aad7641](https://github.com/anyrouter-dev/cli/commit/aad7641d4ac92fcfb4ba50aaf940c8488429fd37))
* **tui:** pick keys, accounts, and models from the CLI ([#9](https://github.com/anyrouter-dev/cli/issues/9)) ([ad95180](https://github.com/anyrouter-dev/cli/commit/ad951805eecb7ee3538c5c1844af8a8099194633))
* **wasm:** gate launcher palette entries behind native feature ([ddc7887](https://github.com/anyrouter-dev/cli/commit/ddc788721473a7a5074de457fb7b1dcada22a036))


### Performance Improvements

* **tui:** open the launcher without blocking on network or which ([#13](https://github.com/anyrouter-dev/cli/issues/13)) ([58fdb8b](https://github.com/anyrouter-dev/cli/commit/58fdb8b16dd8d6b532b57250db89dd00afdcd57e))

## [0.1.10](https://github.com/anyrouter-dev/cli/compare/v0.1.9...v0.1.10) (2026-08-21)


### Features

* **ci:** build every platform, bench size/startup, ship wasm demo ([532a1e0](https://github.com/anyrouter-dev/cli/commit/532a1e08f31a8bcd2567cc5db2269a30ff9f27e4))
* **cli:** auto-update in the background by default ([f3d5edd](https://github.com/anyrouter-dev/cli/commit/f3d5edd43c3185153af4ac88647670ea7f1faff2))
* **cli:** device login, key/model switch, agent install, color TUI ([cc4cccd](https://github.com/anyrouter-dev/cli/commit/cc4cccd144038a0454ba377648e18868e5ddc4c8))
* **cli:** draw a small AR mark in the terminal ([b7a313b](https://github.com/anyrouter-dev/cli/commit/b7a313b68e0bc4154f957351e59836fc7dbd23e7))
* **cli:** draw the AR mark on more terminals ([75e2a79](https://github.com/anyrouter-dev/cli/commit/75e2a79c83845cfaec0c8df446986a6d1e9be5ea))
* **cli:** gh-style auth command group ([47563d6](https://github.com/anyrouter-dev/cli/commit/47563d6e69b7d4b84067c151d329d7c31e361436))
* **cli:** interactive TUI for ar config ([b2c7d1a](https://github.com/anyrouter-dev/cli/commit/b2c7d1a5574fe7951d37ca9073e4271196215f9a))
* **cli:** native anyr 0.1.x with GitHub Releases install ([836f73f](https://github.com/anyrouter-dev/cli/commit/836f73f48c3a8d48d06c1c4ea49fef9f25e83694))
* **cli:** publish a beta from every main push ([ff71b81](https://github.com/anyrouter-dev/cli/commit/ff71b812b056e97eefd36914406db6c5c786752b))
* **cli:** spawn pi alongside claude, codex, and opencode ([56f28d0](https://github.com/anyrouter-dev/cli/commit/56f28d045c8aaa1ededc01e1155927134ffe0474))


### Bug Fixes

* **ci:** resolve release bench binary by absolute path ([4291216](https://github.com/anyrouter-dev/cli/commit/429121641f56e004f7c7fbba596ffbe7eccc2b81))
* **ci:** stamp the beta version after locked tests ([8308aeb](https://github.com/anyrouter-dev/cli/commit/8308aeb3bb168ca37cb399aebd8fe0d74561fe58))
* **cli:** drop install and docs lines from --help ([0707efb](https://github.com/anyrouter-dev/cli/commit/0707efb2a41be16d7634b892426d38fd2e9fb224))
* **cli:** keep Claude opus/sonnet/haiku aliases distinct ([f81e971](https://github.com/anyrouter-dev/cli/commit/f81e971bd75bd15a54aa9a3c2fbb7f7e07ae9257))
* **cli:** login then launcher; group help ([cd8ace1](https://github.com/anyrouter-dev/cli/commit/cd8ace1bd286ac8acdb0c54057ebea5f10258371))
* **cli:** login URL includes the code and opens the browser ([a5e1307](https://github.com/anyrouter-dev/cli/commit/a5e130768a4f7bcaa17c7429ea4dc3738d9a39ab))
* **cli:** open the TUI launcher on a bare terminal run ([0508692](https://github.com/anyrouter-dev/cli/commit/05086924c74529adbb8f098de35454603e86ad22))
* **cli:** print help using the invoked command name ([16c0f1f](https://github.com/anyrouter-dev/cli/commit/16c0f1f779ac3d0ca797cff64264acc8e29ad896))
* **cli:** render a clearer AR mark ([9a2d468](https://github.com/anyrouter-dev/cli/commit/9a2d46872b7b3474ede863b57b0e601be0ba7bfb))
* **cli:** use API key for keys CRUD; drop management-key requirement ([#2](https://github.com/anyrouter-dev/cli/issues/2)) ([53e9442](https://github.com/anyrouter-dev/cli/commit/53e94422996597d2b24d8a759bf0edfa0b1f943b))
* **cli:** wrap pi with AnyRouter key and endpoint ([90246a1](https://github.com/anyrouter-dev/cli/commit/90246a160212c915617bb8b804245179e1701b4d))
* **release:** lock release-please to always-bump-patch ([4b778a2](https://github.com/anyrouter-dev/cli/commit/4b778a242bb137fc0d6fe838950e546f05923153))
* **release:** show full release-please changelog on GitHub Releases ([454e6e3](https://github.com/anyrouter-dev/cli/commit/454e6e37e4da6a46d751d82f6a88e1ddd8257263))

## [0.1.9](https://github.com/anyrouter-dev/cli/compare/v0.1.8...v0.1.9) (2026-08-21)


### Features

* **cli:** auto-update in the background by default ([f3d5edd](https://github.com/anyrouter-dev/cli/commit/f3d5edd43c3185153af4ac88647670ea7f1faff2))
* **cli:** draw a small AR mark in the terminal ([b7a313b](https://github.com/anyrouter-dev/cli/commit/b7a313b68e0bc4154f957351e59836fc7dbd23e7))
* **cli:** draw the AR mark on more terminals ([75e2a79](https://github.com/anyrouter-dev/cli/commit/75e2a79c83845cfaec0c8df446986a6d1e9be5ea))
* **cli:** publish a beta from every main push ([ff71b81](https://github.com/anyrouter-dev/cli/commit/ff71b812b056e97eefd36914406db6c5c786752b))


### Bug Fixes

* **ci:** stamp the beta version after locked tests ([8308aeb](https://github.com/anyrouter-dev/cli/commit/8308aeb3bb168ca37cb399aebd8fe0d74561fe58))
* **cli:** drop install and docs lines from --help ([0707efb](https://github.com/anyrouter-dev/cli/commit/0707efb2a41be16d7634b892426d38fd2e9fb224))
* **cli:** open the TUI launcher on a bare terminal run ([0508692](https://github.com/anyrouter-dev/cli/commit/05086924c74529adbb8f098de35454603e86ad22))
* **cli:** render a clearer AR mark ([9a2d468](https://github.com/anyrouter-dev/cli/commit/9a2d46872b7b3474ede863b57b0e601be0ba7bfb))
* **cli:** use API key for keys CRUD; drop management-key requirement ([#2](https://github.com/anyrouter-dev/cli/issues/2)) ([53e9442](https://github.com/anyrouter-dev/cli/commit/53e94422996597d2b24d8a759bf0edfa0b1f943b))
* **release:** show full release-please changelog on GitHub Releases ([454e6e3](https://github.com/anyrouter-dev/cli/commit/454e6e37e4da6a46d751d82f6a88e1ddd8257263))

## [0.1.8](https://github.com/anyrouter-dev/cli/compare/v0.1.7...v0.1.8) (2026-08-20)

### Bug Fixes

* **cli:** login URL includes the code and opens the browser ([a5e1307](https://github.com/anyrouter-dev/cli/commit/a5e130768a4f7bcaa17c7429ea4dc3738d9a39ab))

## [0.1.7](https://github.com/anyrouter-dev/cli/compare/v0.1.6...v0.1.7) (2026-08-20)

### Bug Fixes

* **cli:** keep Claude opus/sonnet/haiku aliases distinct ([f81e971](https://github.com/anyrouter-dev/cli/commit/f81e971bd75bd15a54aa9a3c2fbb7f7e07ae9257))

## [0.1.6](https://github.com/anyrouter-dev/cli/compare/v0.1.5...v0.1.6) (2026-08-20)

### Bug Fixes

* **cli:** wrap pi with AnyRouter key and endpoint ([90246a1](https://github.com/anyrouter-dev/cli/commit/90246a160212c915617bb8b804245179e1701b4d))

## [0.1.5](https://github.com/anyrouter-dev/cli/compare/v0.1.4...v0.1.5) (2026-08-20)

### Features

* **cli:** interactive TUI for ar config ([b2c7d1a](https://github.com/anyrouter-dev/cli/commit/b2c7d1a5574fe7951d37ca9073e4271196215f9a))

## [0.1.4](https://github.com/anyrouter-dev/cli/compare/v0.1.3...v0.1.4) (2026-08-20)

### Features

* **cli:** gh-style auth command group ([47563d6](https://github.com/anyrouter-dev/cli/commit/47563d6e69b7d4b84067c151d329d7c31e361436))

## [0.1.3](https://github.com/anyrouter-dev/cli/compare/v0.1.2...v0.1.3) (2026-08-20)

### Bug Fixes

* **cli:** login then launcher; group help ([cd8ace1](https://github.com/anyrouter-dev/cli/commit/cd8ace1bd286ac8acdb0c54057ebea5f10258371))

## [0.1.2](https://github.com/anyrouter-dev/cli/compare/v0.1.1...v0.1.2) (2026-08-20)

### Bug Fixes

* **ci:** resolve release bench binary by absolute path ([4291216](https://github.com/anyrouter-dev/cli/commit/429121641f56e004f7c7fbba596ffbe7eccc2b81))

## [0.1.1](https://github.com/anyrouter-dev/cli/compare/v0.1.0...v0.1.1) (2026-08-20)

### Features

* **ci:** build every platform, bench size/startup, ship wasm demo ([532a1e0](https://github.com/anyrouter-dev/cli/commit/532a1e08f31a8bcd2567cc5db2269a30ff9f27e4))
* **cli:** device login, key/model switch, agent install, color TUI ([cc4cccd](https://github.com/anyrouter-dev/cli/commit/cc4cccd144038a0454ba377648e18868e5ddc4c8))
* **cli:** spawn pi alongside claude, codex, and opencode ([56f28d0](https://github.com/anyrouter-dev/cli/commit/56f28d045c8aaa1ededc01e1155927134ffe0474))

### Bug Fixes

* **cli:** print help using the invoked command name ([16c0f1f](https://github.com/anyrouter-dev/cli/commit/16c0f1f779ac3d0ca797cff64264acc8e29ad896))
* **release:** lock release-please to always-bump-patch ([4b778a2](https://github.com/anyrouter-dev/cli/commit/4b778a242bb137fc0d6fe838950e546f05923153))

## [0.1.0](https://github.com/anyrouter-dev/cli/releases/tag/v0.1.0) (2026-08-20)

### Features

* **cli:** native anyr 0.1.x with GitHub Releases install ([836f73f](https://github.com/anyrouter-dev/cli/commit/836f73f48c3a8d48d06c1c4ea49fef9f25e83694))
