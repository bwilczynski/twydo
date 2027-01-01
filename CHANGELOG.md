# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.11.5](https://github.com/bwilczynski/twydo/compare/v0.11.4...v0.11.5) (2027-01-01)


### Added

* keep closed subtasks beneath their open parent in All and lists ([893f000](https://github.com/bwilczynski/twydo/commit/893f000da8a0d07b9d07481f644c3957b2d0ed9f))
* show a parent's undated and closed subtasks in Next 7 Days ([07ae730](https://github.com/bwilczynski/twydo/commit/07ae7305dff04d8f58434d5ffb25a1ce0e12955d)), refs [#321](https://github.com/bwilczynski/twydo/issues/321) [#322](https://github.com/bwilczynski/twydo/issues/322)
* **tui:** mark the closed tasks with a second Ctrl-a ([c2b59c0](https://github.com/bwilczynski/twydo/commit/c2b59c00b17fce9b60dd0a90c24753fe42599199)), refs [#326](https://github.com/bwilczynski/twydo/issues/326)
* **tui:** switch a view between flat and tree layouts with :view ([f345b2a](https://github.com/bwilczynski/twydo/commit/f345b2aeb97650892dbb666b984bf9f5b31099c0)), refs [#328](https://github.com/bwilczynski/twydo/issues/328)


### Fixed

* **backup:** keep finished changes of a deleted list out of doubt ([5e62b0a](https://github.com/bwilczynski/twydo/commit/5e62b0a4e527717886e54f7d460677c70035108c)), refs [#327](https://github.com/bwilczynski/twydo/issues/327)
* **tui:** go on with the next open task after closing one ([8f9ba70](https://github.com/bwilczynski/twydo/commit/8f9ba70c5d803da7fd95657a079ef17c427dce19))
* **tui:** hide the task cursor while the sidebar has focus ([820c6f1](https://github.com/bwilczynski/twydo/commit/820c6f1760f1f1cc475ca50ef87b28fc15a64524)), refs [#329](https://github.com/bwilczynski/twydo/issues/329)
* **tui:** say once that a list is missing on the server ([1f766cc](https://github.com/bwilczynski/twydo/commit/1f766cc0506694d7f05c53e13b9f246e3a2c6fcf)), refs [#325](https://github.com/bwilczynski/twydo/issues/325)
* **tui:** say once that another list is missing after :forget-list ([f31def0](https://github.com/bwilczynski/twydo/commit/f31def0e2c53c3fdb4bcb8985cad9108393bcbcb)), refs [#325](https://github.com/bwilczynski/twydo/issues/325)
* **tui:** say where the subtasks of a parent are when none can be shown ([700485d](https://github.com/bwilczynski/twydo/commit/700485d3b2056e028535a18f3b6df5074c25b92b))

## [0.11.4](https://github.com/bwilczynski/twydo/compare/v0.11.3...v0.11.4) (2026-12-30)


### Added

* **daemon:** move and tag several tasks in one step ([1245f5e](https://github.com/bwilczynski/twydo/commit/1245f5ea3a2b0b6910eca9ff7051286b3c9f7c63))
* **tui:** mark several tasks to move or tag them ([738b8d5](https://github.com/bwilczynski/twydo/commit/738b8d5cfba611f3e4fb18668bb3db2004ddb5fe))


### Fixed

* **core:** keep a moved task when its old list was deleted before undo ([bb82df1](https://github.com/bwilczynski/twydo/commit/bb82df187462d243cdd5a24efe3d694d31d2bfc6))

## [0.11.3](https://github.com/bwilczynski/twydo/compare/v0.11.2...v0.11.3) (2026-12-30)


### Added

* **daemon:** name the task a write leaves in its answer ([d903d8e](https://github.com/bwilczynski/twydo/commit/d903d8e808d55fa68e99e0234751408504f44f84))
* **tui:** find subtasks of collapsed parents with the / filter ([ef2bc08](https://github.com/bwilczynski/twydo/commit/ef2bc08598fa44a025c906e61ccbbd62fc2ee294))
* **tui:** follow a task to its list with gf and return with Ctrl-o ([6b1662f](https://github.com/bwilczynski/twydo/commit/6b1662f6e68e64242423ea9eb0ab8f1a996d4406)), refs [#313](https://github.com/bwilczynski/twydo/issues/313)


### Fixed

* **tui:** bring back the open families after a refused clone ([abe7a43](https://github.com/bwilczynski/twydo/commit/abe7a433b681db36deab428c4ae649a1f8a27072))

## [0.11.2](https://github.com/bwilczynski/twydo/compare/v0.11.1...v0.11.2) (2026-12-30)


### Added

* show when a relative alert fires beside the Alert field ([ebc6a40](https://github.com/bwilczynski/twydo/commit/ebc6a40f277c2e5e46d334b50c78b146679fc0b5))
* **tui:** add arrow keys, Shift-Tab and q to the main view ([af3c0cd](https://github.com/bwilczynski/twydo/commit/af3c0cd559126785f07694265aa8451f79a23c31))
* **tui:** give titles the space a row's own dates leave free ([d56f258](https://github.com/bwilczynski/twydo/commit/d56f25829c7a2d518432747d909416bbce97ab6d)), refs [#278](https://github.com/bwilczynski/twydo/issues/278)
* **tui:** open Due, Start and Notes with D, S and e ([8bd457f](https://github.com/bwilczynski/twydo/commit/8bd457f69e29390bf0738727d934ad55518a0103)), refs [#295](https://github.com/bwilczynski/twydo/issues/295)
* **tui:** retire the n and N task navigation shortcuts ([4618cdd](https://github.com/bwilczynski/twydo/commit/4618cdda7ec7fc6f57554be23da771199ad5b985))


### Fixed

* **tui:** answer a question only while it is on the screen ([0336cde](https://github.com/bwilczynski/twydo/commit/0336cdeb3a35d46b877cde645a13d8dcd0f97c67)), refs [#284](https://github.com/bwilczynski/twydo/issues/284)
* **tui:** clear the connecting message when the first snapshot comes late ([a737184](https://github.com/bwilczynski/twydo/commit/a737184b7d6ec5ec3842f78c33ca4e9415a216dd)), refs [#286](https://github.com/bwilczynski/twydo/issues/286)
* **tui:** ignore unbound modifiers on task commands and confirmations ([3f960f5](https://github.com/bwilczynski/twydo/commit/3f960f5c6e9ac45c8662eb2c220ef48ffb0c4a16))
* **tui:** keep a refused save apart from the message about a lost connection ([148495f](https://github.com/bwilczynski/twydo/commit/148495f961ac3851004378ddb5f1120dd301ad9a))
* **tui:** keep task commands out of the errors and conflicts panels ([f3de598](https://github.com/bwilczynski/twydo/commit/f3de598aedfffc127986a837cc080e0292d82f1b))
* **tui:** keep the list in sight after adding a task with a long title ([95d8f01](https://github.com/bwilczynski/twydo/commit/95d8f015a82418dc20ac2ba2905b9d2c2fba91a2)), refs [#285](https://github.com/bwilczynski/twydo/issues/285)
* **tui:** keep the selected task when a filter is cancelled or cleared ([2effcf6](https://github.com/bwilczynski/twydo/commit/2effcf6ee1d84d7dc44a0e8ee42f911ceeba9f22))
* **tui:** name the keys that work in the picker and on the selected task ([ebe7c29](https://github.com/bwilczynski/twydo/commit/ebe7c294717962767d79eb5dc580d393503657e0))
* **tui:** show that the first d waits for a second one ([b1b3e67](https://github.com/bwilczynski/twydo/commit/b1b3e67ebb1cffca48dc420b11578b4692763671))

## [0.11.1](https://github.com/bwilczynski/twydo/compare/v0.11.0...v0.11.1) (2026-12-29)


### Added

* **backup:** plan a restore into another list ([ca95184](https://github.com/bwilczynski/twydo/commit/ca951840bb8a5a51a9b8b9b47ced897d8ea642e0))
* **cli:** add tdo op cancel and complete --cancel-rest ([708e9b3](https://github.com/bwilczynski/twydo/commit/708e9b3cf0ada9a07b16f2af14f7851e1f62f045))
* **cli:** clone a task with its subtasks ([bd0ebda](https://github.com/bwilczynski/twydo/commit/bd0ebda5df0bd5d6a502426b695d4350b3b53edb))
* **cli:** restore into another list and from another backup folder ([3963287](https://github.com/bwilczynski/twydo/commit/3963287d65a3a978417da4c8634994f7d92717bc))
* **core:** cancel a task that is not needed ([d876360](https://github.com/bwilczynski/twydo/commit/d876360c3096521173d2d9bdda2f811742496a18))
* **daemon:** restore from another backup folder and into another list ([6039aff](https://github.com/bwilczynski/twydo/commit/6039aff111e8c306f6384854e70c9ff796b3990e))
* **tui:** cancel with X and choose what happens to open subtasks ([55faa70](https://github.com/bwilczynski/twydo/commit/55faa70e2aa9541ee11f5d89b9f9edf18a269de2))
* **tui:** clone the selected task with c ([db1d8f1](https://github.com/bwilczynski/twydo/commit/db1d8f1368b7d991252b0322b0db7b9af79fb3b0))
* **tui:** show the next date after closing a repeating task ([b7177f8](https://github.com/bwilczynski/twydo/commit/b7177f883c40b11ff1cb3e17e3eeceaa661fc4c7)), refs [#275](https://github.com/bwilczynski/twydo/issues/275)
* **tui:** show where a new task goes before it is saved ([90324dd](https://github.com/bwilczynski/twydo/commit/90324dd32952be400b68a2f4297d20d9de3e9e64))
* **web:** show cancelled tasks with a cross ([b3865f2](https://github.com/bwilczynski/twydo/commit/b3865f2b6aa53697e6d6352fee0df2bf9188f679))


### Fixed

* **backup:** do not take an older backup for the latest when one cannot be read ([b763192](https://github.com/bwilczynski/twydo/commit/b7631923918e7a42952e22afb2549d17ea386e6e))
* **backup:** notice every change of a manifest between preview and restore ([a20bd61](https://github.com/bwilczynski/twydo/commit/a20bd617f129aa8bd9d41e9abfd0ad1d47129032))
* **backup:** refuse a list the server emptied also after a failed sync ([71accc7](https://github.com/bwilczynski/twydo/commit/71accc720a2ec5f3433843928421e435184c9830))
* **backup:** stop a restore when the backup disk fails while it is read ([7813dcf](https://github.com/bwilczynski/twydo/commit/7813dcf5f8160bdd4ba77321322368ad36bdb1cb))
* **core:** add a subtask after siblings without a number ([3f3cd9e](https://github.com/bwilczynski/twydo/commit/3f3cd9e18c5dbb318c2b2b5159411131f15aeb87))
* **core:** hold reminders while a redone completion waits for a sync ([a9cd406](https://github.com/bwilczynski/twydo/commit/a9cd406e583dde11105d586638053a0ef5e7ab22))
* **core:** refuse a family write when a sync changed what it passes over ([23ce2ea](https://github.com/bwilczynski/twydo/commit/23ce2ea807c76f72a361f29abeb786a8d3b032d5))
* **daemon:** retry the sync soon after the machine wakes ([3629810](https://github.com/bwilczynski/twydo/commit/3629810b9e458a83e039aa1c3477ecb25af8d3ae))
* **sync:** keep lists held that the server emptied all at once ([e0c565b](https://github.com/bwilczynski/twydo/commit/e0c565b799320b542b076e419f90cc0380083321))
* **sync:** name no other list in the command to apply an emptying ([3853d5b](https://github.com/bwilczynski/twydo/commit/3853d5b29102ff96e01451f252fa9339e790dc91))
* **sync:** take no list without tasks as proof of a healthy server ([29499f6](https://github.com/bwilczynski/twydo/commit/29499f6b596041adb9cd3f96fd2031bc8fa50335))
* **tui:** drop the undo hint of a refused queued write ([d4efd95](https://github.com/bwilczynski/twydo/commit/d4efd95298c497ae826f709ecb9194b5d393025f))
* **tui:** keep questions in sight and show every refused write ([7ae409d](https://github.com/bwilczynski/twydo/commit/7ae409d08858bf99ea3e59d60d306dff3354c904))
* **tui:** keep the active / filter visible and count what it hides ([8e156b9](https://github.com/bwilczynski/twydo/commit/8e156b9b84c91dc690ecc5f0699b577cfc8faa29)), refs [#273](https://github.com/bwilczynski/twydo/issues/273)
* **tui:** scroll Help and keep its keys away from the view behind ([5815bad](https://github.com/bwilczynski/twydo/commit/5815bad74285783cdfb2193bb3d57165870cf038)), refs [#277](https://github.com/bwilczynski/twydo/issues/277)

## [0.11.0](https://github.com/bwilczynski/twydo/compare/v0.10.2...v0.11.0) (2026-12-27)


### ⚠ BREAKING CHANGES

* **tui:** :list-backups and :export-list-backup are gone; use :deleted-lists and :export-deleted-list.

### Added

* **backup:** show in the preview what a restore replaces ([e011788](https://github.com/bwilczynski/twydo/commit/e011788e26b01b90955e8769949d76d5f083e45f))
* **tui:** browse automatic backups and restore from them ([c18ad7b](https://github.com/bwilczynski/twydo/commit/c18ad7b6461b56e3b181826a502b98b332f9ee3c))
* **tui:** find a sidebar entry with / ([547d1b9](https://github.com/bwilczynski/twydo/commit/547d1b998a07c9dd4900d3174ac69ac17ca2bbdf))
* **tui:** rename :list-backups to :deleted-lists ([18ed570](https://github.com/bwilczynski/twydo/commit/18ed570f36f2ce13bba1ab272cdd78a69b554173))


### Fixed

* **backup:** let undo take back a restore ([b5dea46](https://github.com/bwilczynski/twydo/commit/b5dea461bf30effe1ee7cb601bef847fbbeb5fa5))
* **backup:** show when only the kind of a custom field changed ([6b0f63a](https://github.com/bwilczynski/twydo/commit/6b0f63acf554dae6b9e450d515c1b099366ae77b))
* **daemon:** do not call an applied queued write cancelled ([b39c8e9](https://github.com/bwilczynski/twydo/commit/b39c8e9c6f087bb4462d4e1de798b35cadbf561d))

## [0.10.2](https://github.com/bwilczynski/twydo/compare/v0.10.1...v0.10.2) (2026-12-27)


### Added

* **backup:** back up tasks automatically ([965b213](https://github.com/bwilczynski/twydo/commit/965b2132aeac086594ccf1b14eeea4862114f799)), refs [#23](https://github.com/bwilczynski/twydo/issues/23)
* **backup:** put back old and damaged tasks on request ([b873307](https://github.com/bwilczynski/twydo/commit/b87330783a547985caee15b61ed73d26e4772e6e)), refs [#23](https://github.com/bwilczynski/twydo/issues/23)
* **backup:** restore missing tasks from a backup ([ca4d3bc](https://github.com/bwilczynski/twydo/commit/ca4d3bc142a5b72ff748b99cad571fac8c3aae00)), refs [#23](https://github.com/bwilczynski/twydo/issues/23)
* **cli:** add tdo backup restore ([37eedc0](https://github.com/bwilczynski/twydo/commit/37eedc0ea05ea692bce45ab20af9bfc8b000b4da)), refs [#23](https://github.com/bwilczynski/twydo/issues/23)
* **cli:** add tdo backup to find, compare and extract lost tasks ([59f75fc](https://github.com/bwilczynski/twydo/commit/59f75fc1a9db891458567d8586fedf8a4f1279fa)), refs [#23](https://github.com/bwilczynski/twydo/issues/23)
* **core:** keep named search queries in the config ([2179ce6](https://github.com/bwilczynski/twydo/commit/2179ce632c823643144369c15be3b7f7a0ed4ae1))
* **daemon:** save, change and reorder filters ([dc80a63](https://github.com/bwilczynski/twydo/commit/dc80a634ac2d03f6e2448c2ac19a9a4adabadb7c))
* **tui:** open saved filters from the sidebar ([1028d2f](https://github.com/bwilczynski/twydo/commit/1028d2f6dabc8860baf60c9681db4d85f70aa209))
* **tui:** reorder filters in the sidebar ([75e0e8d](https://github.com/bwilczynski/twydo/commit/75e0e8d22c5577f72938ff137e52e6ccc1269375))
* **tui:** save a search as a filter and edit it ([0601a5e](https://github.com/bwilczynski/twydo/commit/0601a5e7399535d21e99451b9c2755d68c2ba41d))
* **tui:** show failing backups and sudden losses ([49c0c38](https://github.com/bwilczynski/twydo/commit/49c0c387c9eb763778182bccbe340f8dcf743f4c)), refs [#23](https://github.com/bwilczynski/twydo/issues/23)


### Fixed

* **core:** archive a list when the config is a symlink ([cca6027](https://github.com/bwilczynski/twydo/commit/cca60272be5d4dcf2bf4a93839047c201ad25306))

## [0.10.1](https://github.com/bwilczynski/twydo/compare/v0.10.0...v0.10.1) (2026-12-26)


### Added

* **cli:** add shell completion for zsh, bash and fish ([6dbbf33](https://github.com/bwilczynski/twydo/commit/6dbbf33b0761bd34b149172b7e6524ea8fd1fba3)), refs [#100](https://github.com/bwilczynski/twydo/issues/100)
* **cli:** list all tags with tdo tags ([137fdbd](https://github.com/bwilczynski/twydo/commit/137fdbd554953150e1958cef6ea3fef2d1fcaf07))
* **tui:** complete commands and their lists on the command line ([abf6385](https://github.com/bwilczynski/twydo/commit/abf638520576f310082b3f36535cbfe5fca9e9fb))
* **tui:** complete filters, lists and fields in a query ([72207e5](https://github.com/bwilczynski/twydo/commit/72207e500f85d9ab910a1d55a554d21361737fc9))
* **tui:** complete the name of a new custom field ([e245991](https://github.com/bwilczynski/twydo/commit/e245991102b39fe91a7b97c6b3c00101524d60d2))
* **tui:** preview the color on the list card ([7936645](https://github.com/bwilczynski/twydo/commit/793664540d9ed103cb0428029446ab35100c9352)), refs [#242](https://github.com/bwilczynski/twydo/issues/242)
* **tui:** show existing tags and complete them with tab ([6f85325](https://github.com/bwilczynski/twydo/commit/6f8532523346b094f88632598fb626b132fcaabd))
* **tui:** show when a task was completed in details ([9d0151c](https://github.com/bwilczynski/twydo/commit/9d0151c142763402b886af55ea7b91dffe8f46f5)), refs [#244](https://github.com/bwilczynski/twydo/issues/244)


### Fixed

* **cli:** refuse a vanished vdir in config init ([a2cf145](https://github.com/bwilczynski/twydo/commit/a2cf145d56fb46d9f4202d3df690c356c6393fd6)), refs [#250](https://github.com/bwilczynski/twydo/issues/250)
* **daemon:** create a missing vdir on startup instead of refusing to run ([5899e05](https://github.com/bwilczynski/twydo/commit/5899e0550bd2096325695aff5a15237e5af10cf3)), refs [#200](https://github.com/bwilczynski/twydo/issues/200)

## [0.10.0](https://github.com/bwilczynski/twydo/compare/v0.9.0...v0.10.0) (2026-12-25)


### ⚠ BREAKING CHANGES

* **core:** protocol generation 8. Let queued changes finish, then update tdo on every machine before you add a field to any task. An older tdo cannot edit or complete a task with two or more fields, and when it completes a repeating task with one field, it leaves the old value on the next occurrence.

### Added

* **cli:** add tdo query to search tasks from scripts ([0d694af](https://github.com/bwilczynski/twydo/commit/0d694af84643964204e472155d59c42cf894df5c))
* **cli:** set and remove custom fields ([bc17f8b](https://github.com/bwilczynski/twydo/commit/bc17f8b887e2c372b72af5fd1c7b9e156d8e55a5))
* **cli:** set and remove tags with tdo op ([93dbae5](https://github.com/bwilczynski/twydo/commit/93dbae5921d40be204674b54244594d2595670c7))
* **core:** add a query language for searching tasks ([1240e4b](https://github.com/bwilczynski/twydo/commit/1240e4b2f8e5be9542db7fefe9039cc81f97e75b))
* **core:** carry custom fields through the edit form ([7bcd280](https://github.com/bwilczynski/twydo/commit/7bcd28017dc07ffc73d3376f42b13b0f0254dead))
* **core:** edit custom fields on tasks ([f7416c7](https://github.com/bwilczynski/twydo/commit/f7416c70e8c768fd957d8661d566ae46109044ee))
* **core:** empty this-time fields when a repeating task advances ([de33807](https://github.com/bwilczynski/twydo/commit/de338071a87fe84920c466139a1615dacbdba902))
* **core:** keep tags on tasks ([258ce73](https://github.com/bwilczynski/twydo/commit/258ce73b0e18077968de2e47c8853f412e9f6ffa))
* **core:** read custom fields and the occurrence stamp ([b74cb0e](https://github.com/bwilczynski/twydo/commit/b74cb0e48f5c078cb54135f9b3766fe60d7e793c))
* **core:** search by tag ([b2a3980](https://github.com/bwilczynski/twydo/commit/b2a398047d5b11da7638d6c90e7419479315c523))
* **tools:** add mise run try for the current build ([b9fba85](https://github.com/bwilczynski/twydo/commit/b9fba8521d517b4500b58bef74abe51071988e04))
* **tui:** add a search view across all lists ([0681390](https://github.com/bwilczynski/twydo/commit/06813909429ff555eb91ca5cdb9ab1c3bea1e8cf))
* **tui:** edit tags on the card ([129e0e2](https://github.com/bwilczynski/twydo/commit/129e0e2da867981c29643f29b0b274daa413176f))
* **tui:** fill in custom fields on the edit card ([66f6574](https://github.com/bwilczynski/twydo/commit/66f65744beee9bf6ef56ac4ac432d3519d3a3f4c))
* **tui:** show custom fields in the details pane and on the card ([1c22c6d](https://github.com/bwilczynski/twydo/commit/1c22c6d669b23d5128fd5c2a9355f09abb73d900))
* **tui:** show tags in the list and in details ([614e82c](https://github.com/bwilczynski/twydo/commit/614e82cf4208f98676b94e499fb1a43add7808e0))
* **tui:** show tags that differ in a conflict ([d0af49b](https://github.com/bwilczynski/twydo/commit/d0af49bb0b49f15e6016fc5f6a59346252fabebc))
* **tui:** show the fields that differ in a conflict ([401d17a](https://github.com/bwilczynski/twydo/commit/401d17a4fc81000bf3bf9e5ec76dd8c6f740b04e))


### Fixed

* **tui:** ignore a task key when the selected row changed unseen ([8cb06dc](https://github.com/bwilczynski/twydo/commit/8cb06dcfb7cfe659ba57885363cfc31d6577a6e9))

## [0.9.0](https://github.com/bwilczynski/twydo/compare/v0.8.5...v0.9.0) - 2026-12-23

### Added

- *(tui)* ask whether a changed due is for this occurrence only
- *(cli)* move the due of one occurrence with --only-this
- *(core)* [**breaking**] change the due of one occurrence of a repeating task
- *(web)* ask whether a changed due is for this occurrence only

### Fixed

- *(core)* read typed times in the configured time zone
- *(tui)* empty details and hide the task position in the sidebar
- *(tui)* refuse an edit card saved after a daemon restart
- *(tui)* let a refused edit card be saved again
- *(core)* preview the repeat rule that a save writes
- *(core)* accept a new due and repeat saved together

## [0.8.5](https://github.com/bwilczynski/twydo/compare/v0.8.4...v0.8.5) - 2026-12-21

### Added

- *(tui)* show field format help with ? on the edit card

### Fixed

- *(tui)* keep rows in place after emoji with a variation selector

## [0.8.4](https://github.com/bwilczynski/twydo/compare/v0.8.3...v0.8.4) - 2026-12-20

### Added

- *(tui)* start in the sidebar and widen details

### Fixed

- *(tui)* move and delete by grapheme in text fields

## [0.8.3](https://github.com/bwilczynski/twydo/compare/v0.8.2...v0.8.3) - 2026-12-19

### Fixed

- *(tui)* draw the field cursor as a block over the text
- *(daemon)* forget a picked list by id when another shares its name
- *(daemon)* refuse a write waiting for the lane once shutdown begins

## [0.8.2](https://github.com/bwilczynski/twydo/compare/v0.8.1...v0.8.2) - 2026-12-19

### Added

- *(tui)* move the cursor in list, picker, search and command fields
- *(tui)* move the cursor in card fields and the new row
- *(tui)* add a one-line editor with a movable cursor
- *(tui)* reorder lists in the sidebar with a move mode
- *(core)* reorder a heading's lists as sequential list edits
- *(core)* write list order with the best-effort list edit
- *(core)* sort sidebar lists by their synced order
- *(core)* plan the fewest list order writes
- *(daemon)* add lists.reorder

### Fixed

- *(tui)* offer only open parents in the task's own list when moving
- *(core)* refuse an outdent that names another list

## [0.8.1](https://github.com/bwilczynski/twydo/compare/v0.8.0...v0.8.1) - 2026-12-18

### Added

- *(tui)* put next 7 days after today on the number keys
- *(core)* replace next 3 days with a next n days view
- *(daemon)* serve next_days views with a days parameter
- *(web)* open next n days views with their day count

## [0.8.0](https://github.com/bwilczynski/twydo/compare/v0.7.5...v0.8.0) - 2026-12-16

### Added

- *(core)* [**breaking**] make the twydo task format the sole runtime format
- *(cli)* add tdo import to copy a frozen account
- views, reminders, tui and phone app on the twydo format
- *(core)* run every task write on the twydo format
- *(core)* add the offline 2do import engine
- *(core)* read, create and edit tasks in the twydo format
- *(core)* add the repeat engine for twydo's own task format

### Fixed

- *(sync)* refuse list deletion cleanly when the server cannot delete

## [0.7.5](https://github.com/bwilczynski/twydo/compare/v0.7.4...v0.7.5) - 2026-12-02

### Added

- *(gate)* admit ending families, yearly and count checklists and ended reopen behind contracts
- *(gate)* admit date-only starts on recurring checklists behind their contract
- *(gate)* admit yearly after-done repeats behind their contract
- *(core)* reopen the last occurrence of any ended series
- *(compat)* add unverified contracts for the unlock round

### Fixed

- *(gate)* give ended checklist reopen its own row and check its items
- *(gate)* refuse yearly after-done outside the captured shape

## [0.7.4](https://github.com/bwilczynski/twydo/compare/v0.7.3...v0.7.4) - 2026-11-30

### Added

- *(daemon)* add a dashboard view for display devices
- *(daemon)* add due_date to view rows

## [0.7.3](https://github.com/bwilczynski/twydo/compare/v0.7.2...v0.7.3) - 2026-11-23

### Added

- *(gate)* admit checklist repeat variants behind contracts
- *(gate)* admit project repeat changes behind the project contract
- *(compat)* add unverified contracts for repeat variants
- *(gate)* allow after-done edits at any interval

## [0.7.2](https://github.com/bwilczynski/twydo/compare/v0.7.1...v0.7.2) - 2026-11-23

### Added

- *(gateway)* send today's open count with each push
- *(daemon)* pass today's open count to the notification command
- *(daemon)* add settings.get for the phone's settings screen
- *(gateway)* let phones read settings.get
- *(web)* move reminders into a settings screen
- *(web)* new app icon
- *(web)* keep the app badge at today's open count
- *(web)* set the app badge from reminder pushes

## [0.7.1](https://github.com/bwilczynski/twydo/compare/v0.7.0...v0.7.1) - 2026-11-22

### Added

- *(gateway)* add the push command for the notifier
- *(daemon)* report reminder failures in views.get
- *(daemon)* pass the reminder key and uid to the notification command
- *(gateway)* send reminders to push services
- *(gateway)* let a phone register its push subscription
- *(gateway)* keep a vapid key and push subscriptions
- *(gateway)* encrypt web push messages and sign vapid tokens
- *(web)* turn reminders on from the views tab
- *(web)* show pushed reminders and open their task

## [0.7.0](https://github.com/bwilczynski/twydo/compare/v0.6.3...v0.7.0) - 2026-11-21

### Added

- *(tui)* type a start time in the start field
- *(core)* [**breaking**] start times in start edits and new tasks
- *(gate)* admit start times behind set-start.time
- *(core)* read start times from 2do metadata
- *(web)* slide pushed screens in and out

### Fixed

- *(sync)* hold the record of a list emptied on the server
- *(web)* strike through done items instead of dimming them ([#155](https://github.com/bwilczynski/twydo/pull/155))

## [0.6.3](https://github.com/bwilczynski/twydo/compare/v0.6.2...v0.6.3) - 2026-11-20

### Added

- *(daemon)* check a task form with tasks.form
- *(daemon)* return the edit form with tasks.get
- *(gateway)* let phones edit, create and delete tasks

## [0.6.2](https://github.com/bwilczynski/twydo/compare/v0.6.1...v0.6.2) - 2026-11-20

### Added

- *(daemon)* add tasks.get for one task and its children
- *(gateway)* let devices read a task and phones reopen

## [0.6.1](https://github.com/bwilczynski/twydo/compare/v0.6.0...v0.6.1) - 2026-11-19

### Added

- *(sync)* apply lists emptied on the server when nothing local is lost
- *(daemon)* add views.list for thin clients
- *(daemon)* serve every sidebar view from views.get
- *(daemon)* add a sync summary to views.get
- *(daemon)* log sync state changes to stderr
- *(gateway)* allow views.list for phones and displays

## [0.6.0](https://github.com/bwilczynski/twydo/compare/v0.5.0...v0.6.0) - 2026-11-18

### Added

- *(web)* add the phone app project with typed json-rpc data layer
- *(web)* add inbox and today screens with capture and undo
- *(gateway)* ship a container image with the daemon and the gateway
- *(cli)* add tdo gateway to serve the phone app
- *(daemon)* add views.get for thin clients
- *(gateway)* bridge device websockets to the daemon
- *(gateway)* serve the web app, pairing and device auth over http
- *(gateway)* allowlist and rewrite device requests per role
- *(gateway)* add the gateway crate with device pairing state

### Fixed

- *(core)* date zoned due and start values in the configured timezone

## [0.5.0](https://github.com/bwilczynski/twydo/compare/v0.4.2...v0.5.0) - 2026-11-16

### Added

- *(config)* [**breaking**] remove the list_python setting
- *(lists)* [**breaking**] remove the python helper around vdirsyncer
- *(sync)* discover lists without the python helper
- *(lists)* run list operations in process
- *(lists)* add a rust caldav client for list calls
- *(daemon)* [**breaking**] protocol generation 3

### Fixed

- *(lists)* check ca_file before fetching the password
- *(sync)* refuse to adopt a list on another host
- *(lists)* leave what the password command started running
- *(lists)* say why refreshing vdirsyncer's collections failed
- *(sync)* let a paired list with an unusual id through discovery
- *(lists)* [**breaking**] refuse to resume an operation started by an older twydo
- *(lists)* keep every failure after a write marked as sent
- *(lists)* report connection and tls failures as such
- *(lists)* mark failures before a write as not sent
- *(lists)* bound the password command and tighten the caldav client
- *(daemon)* withdraw the stop request before announcing sync.finished

## [0.4.2](https://github.com/bwilczynski/twydo/compare/v0.4.1...v0.4.2) - 2026-11-15

### Fixed

- *(tui)* keep the card's typing over a task that changed meanwhile
- *(store)* skip a queued undo step with no entry and no claim

## [0.4.1](https://github.com/bwilczynski/twydo/compare/v0.4.0...v0.4.1) - 2026-11-14

### Added

- *(tui)* edit a task's alert on the card with A
- *(cli)* set and remove an alert with --alert
- *(gate)* admit custom alert edits behind set-alert.task
- *(core)* add a custom alert edit

### Fixed

- *(remind)* count 2do alerts from the due time

## [0.4.0](https://github.com/bwilczynski/twydo/compare/v0.3.3...v0.4.0) - 2026-11-14

### Added

- *(cli)* add tdo notify test and select the platform sink
- *(core)* plan reminder deliveries and the morning digest
- *(core)* add the notifications configuration table
- *(daemon)* deliver reminders from a notifier thread

## [0.3.3](https://github.com/bwilczynski/twydo/compare/v0.3.2...v0.3.3) - 2026-11-14

### Added

- *(tui)* show the discard question in the card footer
- *(tui)* ask before discarding an edited card

### Fixed

- *(tui)* open the sidebar entry under the cursor on j/k
- *(daemon)* check the collection fence before planning a write
- *(daemon)* gate edits drained during a sync with the daemon's matrix
- *(daemon)* publish drained changes when the write that drained them fails

## [0.3.2](https://github.com/bwilczynski/twydo/compare/v0.3.1...v0.3.2) - 2026-11-13

### Added

- *(tui)* name the task type in details
- *(tui)* mark projects and checklists on every row

### Fixed

- *(tui)* mark checklists with a single-width glyph

## [0.3.1](https://github.com/bwilczynski/twydo/compare/v0.3.0...v0.3.1) - 2026-11-13

### Added

- *(cli)* name each list next to its id in tdo status
- *(tui)* show the inbox first in the focus lists
- *(tui)* toggle parents with Enter in every view

### Fixed

- *(tui)* keep the Enter chain's row after items that arrive late
- *(lists)* default the helper's interpreter to vdirsyncer's own

## [0.3.0](https://github.com/bwilczynski/twydo/compare/v0.2.2...v0.3.0) - 2026-11-12

### Added

- *(tdo)* guided setup with tdo config init
- *(tdo)* tdo config check
- *(config)* [**breaking**] own the CalDAV settings and generate the vdirsyncer config
- *(sync)* render the vdirsyncer config from [sync]
- *(daemon)* protocol generation 2

### Fixed

- *(tdo)* config check password hint depends on the failure
- *(lists)* keep config-path log out of the fake server state; sync schema description
- *(tdo)* config check emulates vdirsyncer's password reading and checks the state dir is writable
- *(tdo)* client no-config error points at tdo config init
- *(config)* reject empty init flags and blank password_command
- *(tdo)* config check verifies tdo is on PATH and keeps partial password output
- *(tdo)* write ca_file home-relative; stronger symlink test
- *(tdo)* config check keeps the tty, bounds pipe reads, skips by dependency
- *(lists)* refuse to resume a list operation recorded before the generated config
- *(lists)* recovery points the helper at the generated vdirsyncer config
- *(sync)* ensure the generated config after the shutdown hold; document test seam; inode test
- *(sync)* generate the vdirsyncer config only under the run lock

## [0.2.2](https://github.com/bwilczynski/twydo/compare/v0.2.1...v0.2.2) - 2026-11-12

### Added

- *(tdo)* delete lists from the sidebar
- delete lists from CalDAV after a verified backup
- enable best-effort list rename and recolor
- *(helper)* delete a list collection after revalidating its backup
- *(compat)* accept best-effort list metadata and deletion

### Fixed

- *(tdo)* close only the finished list's delete confirmation
- *(helper)* check for a vdirsyncer 404 without requiring vdirsyncer
- *(core)* finish interrupted, partial and unsent list deletions
- *(core)* record the retired copy of a deleted list in its operation
- *(helper)* reconcile an uncertain delete despite local edits
- always retire a list the server has deleted
- *(helper)* accept only 200, 202, 204 or 404 as a completed delete

## [0.2.1](https://github.com/bwilczynski/twydo/compare/v0.2.0...v0.2.1) - 2026-11-11

### Added

- *(compat)* verify discovery of phone-created lists ([#76](https://github.com/bwilczynski/twydo/pull/76))
- *(tdo)* add tdo sync --discover and :discover
- *(daemon)* discover lists at startup and on request
- *(sync)* discover lists created on other devices

## [0.2.0](https://github.com/bwilczynski/twydo/compare/v0.1.9...v0.2.0) - 2026-11-11

### Added

- *(compat)* [**breaking**] replace session gates with operation contracts
- *(compat)* define typed operation contracts and v2 validation

### Fixed

- *(compat)* name the refused write and its matrix entry in refusals

## [0.1.9](https://github.com/bwilczynski/twydo/compare/v0.1.8...v0.1.9) - 2026-11-11

### Added

- *(tdo)* warn while no service unit is installed
- *(tdo)* the daemon's service unit: install, status, start, stop and upgrade
- *(tdo)* service unit naming, rendering and manager commands
- *(tdo)* tdo status asks the daemon; no client reads the vdir
- *(daemon)* conflicts.show; tdo conflicts reads through the daemon
- *(daemon)* export; tdo export-json asks the daemon
- *(daemon)* check.report; tdo check and op check ask the daemon
- *(tdo)* list and recovery panels read through the daemon
- *(tdo)* the TUI runs on the daemon; remove the file and preference watchers
- *(tdo)* a link thread that feeds the TUI from the daemon
- *(tdo)* tdo sync and conflict resolution through the daemon; remove the batch waiter
- *(tdo)* tdo op talks to the daemon
- *(tdo)* connect to the daemon, starting it on demand
- *(daemon)* per-list sync state, lists.pending and an input.parse anchor
- *(daemon)* list and resolve conflicts with replayable resolutions
- *(daemon)* reap an orphaned vdirsyncer and stop cleanly during a sync
- *(daemon)* stop a running sync and switch automatic sync
- *(daemon)* run syncs as jobs on the vdir lane with job.get
- *(daemon)* watch the vdir and add the hidden tdo daemon command
- *(core)* record requests on journal entries and queue items
- manage lists and recovery from the TUI
- gate title and notes edits by preserved fields
- *(daemon)* run list create, update, archive and delete as jobs
- *(daemon)* reload config.toml live and parse typed dates and repeats
- *(daemon)* journal list, recover, revert and abandon
- *(daemon)* serve lifecycle methods on a private Unix socket
- *(daemon)* add wire types for tasks and snapshots
- preserve and export raw collection deletion backups
- manage CalDAV lists through a durable vdirsyncer adapter
- persist local list archiving
- *(daemon)* forget and recover lists as jobs and list their backups
- *(daemon)* schedule startup, periodic and batched syncs
- *(daemon)* let clients read enum values they do not know
- *(daemon)* queue writes during long jobs and drain them after
- *(daemon)* apply task writes with sessions, replay and based_on
- *(daemon)* publish snapshots, status and change events
- *(daemon)* generate the OpenRPC schema and guard breaking changes
- *(daemon)* define the JSON-RPC protocol types

### Fixed

- *(daemon)* answer panicking requests and drop clients that stop reading
- *(daemon)* back off on accept errors, exit on a second signal, report unreadable queue items
- *(daemon)* keep the outcome-event order and finish drained items of a failed sync
- *(daemon)* replay creates and cancelled undos exactly, index requests
- recover interrupted list metadata writes
- *(daemon)* show queued edits as pending while a sync holds the vdir

## [0.1.8](https://github.com/bwilczynski/twydo/compare/v0.1.7...v0.1.8) - 2026-11-08

### Fixed

- *(tui)* strike through completed task titles
- *(tui)* keep completion cursor out of Done

## [0.1.7](https://github.com/bwilczynski/twydo/compare/v0.1.6...v0.1.7) - 2026-11-08

### Added

- add gated item relocation and structure commands
- gate recurring checklist scheduling by write scope
- gate task and family moves by relocation effects
- reopen detached history by lifecycle effects
- admit deletion by exact resource scope

### Fixed

- avoid repeated collection scans in permission reports
- *(cli)* keep queued refusal details out of permission reports
- *(cli)* align task checks with queued operation permissions
- *(cli)* separate data health from operation permissions

## [0.1.6](https://github.com/bwilczynski/twydo/compare/v0.1.5...v0.1.6) - 2026-11-07

### Added

- *(tui)* reorder checklist and project items
- enable verified checklist and project item deletion

## [0.1.5](https://github.com/bwilczynski/twydo/compare/v0.1.4...v0.1.5) - 2026-11-06

### Added

- *(tui)* show sync activity in the status line
- *(op)* queue writes during a sync; --wait for the outcome
- *(tui)* queue saves during a sync instead of asking to stop it
- *(sync)* the runner drains the write queue
- *(store)* undo and redo of queued edits
- *(views)* show queued edits over the loaded files
- *(tui)* choose lists by name when forgetting
- batched syncs after edits and an automatic-sync switch
- *(sync)* batch waiter process (tdo sync --background --when-due)
- *(sync)* batching rule and automatic-sync switch
- *(config)* add batch_size and max_wait_secs; retire after_edit
- *(tui)* reload when any sync ends
- limit list Done sections to the last 30 days
- show future and completed work in lists
- *(store)* one write path that queues while the vdir is busy
- *(store)* on-disk write queue
- *(sync)* record a sync-ended event for every run

### Fixed

- *(op)* say once that --wait is waiting for a sync; document queued op in sync.md
- *(sync)* preserve missing-list guidance during rediscovery
- *(tui)* fit forget confirmation to its wrapped text
- *(sync)* turn sync on even when the edits cannot be read
- *(sync)* keep edits counted after an orphan stop
- *(sync)* wait for a pause before a size-triggered sync
- *(config)* keep after_edit = false suppressing syncs until batching lands
- preserve selection when reopening detached children
- *(sync)* capture manifest before draining queued edits
- *(store)* keep recoverable queued writes pending after I/O errors
- *(store)* preserve commit order when draining queued edits
- *(sync)* no rerun after a stopped pass; the queue never fails a sync
- *(store)* undo skips a queued step a drain refused
- *(sync)* age drained edits from when they were queued
- *(store)* keep a submitted item queued when the recheck drain fails
- *(sync)* recheck batch deadlines while the waiter sleeps

### Performance

- *(views)* list the journal once per overlay

## [0.1.4](https://github.com/bwilczynski/twydo/compare/v0.1.3...v0.1.4) - 2026-11-05

### Added

- confirm deleted lists and recover preserved tasks

### Fixed

- keep the sync message visible when the reload after it fails
- refresh task lists after manual sync
- sync backup directories before retiring lists
- preserve retired lists and recover their local tasks safely

## [0.1.3](https://github.com/bwilczynski/twydo/compare/v0.1.2...v0.1.3) - 2026-11-05

### Added

- *(compat)* unlock scoped repeating checklist creation and item deletion
- *(compat)* verify scoped from-completion editing
- *(compat)* verify until completion and occurrence reopening
- *(compat)* verify monthly recurring checklist workflows
- *(compat)* verify plain daily and yearly repeat changes
- *(core)* prepare scoped checklist writes with durable family checks

### Fixed

- use the same family item order in details
- keep the next item row at the end of its family
- *(compat)* restrict completion repeat changes to captured transitions
- append family items with guarded ordering positions
- preserve checklist and project item display order
- *(store)* retain checklist family guards through journal replay
- *(core)* assign new checklist history parent identities

## [0.1.2](https://github.com/bwilczynski/twydo/compare/v0.1.1...v0.1.2) - 2026-11-04

### Added

- *(compat)* verify completing every repeat kind and editing daily and weekly tasks
- *(compat)* allow weekly and monthly repeat changes in verified mode
- *(compat)* allow type changes in verified mode
- *(tui)* change a task's type with ct, cp and cc
- *(tui)* add tasks and items inline with o, O and a
- *(tui)* edit tasks in an in-place card with list, type and repeat
- *(cli)* add items, kinds and repeats with tdo op
- *(core)* gate new items, repeats and conversions; grouped save
- *(core)* create projects, checklists, items and repeating tasks
- *(core)* complete every repeat kind Twydo can create
- *(core)* change a task's type between task, checklist and project
- *(core)* set and remove repeat rules as 2Do writes them
- *(core)* parse typed repeat rules

### Fixed

- *(compat)* keep completing until series unverified
- *(gate)* say 2Do cannot show the repeat kinds it misreads, and follow the verified matrix
- choosing the type a task already declares writes nothing
- *(tui)* say that emptying a repeating task's repeat removes it
- *(gate)* setting, removing or reshaping a repeat needs the repeat rows
- *(core)* keep the original repeat count when a repeat edit leaves the ending unchanged
- *(repeatinput)* split a short period on a character, not a byte
- *(gate)* refuse an interval on a repeat on set weekdays
- *(store)* hold the parent when creating an item
- *(store)* rescan a task's items before changing its type
- *(gate)* refuse changing the interval of an Nth-weekday repeat
- *(gate)* say why reopening an ended series is refused before the matrix rows
- *(gate)* refuse completing a recurring project that ends or repeats from completion
- *(core)* write 2Do's own code 6 for a last-weekday repeat
- *(store)* treat ending a series in place as a repeat completion
- *(core)* complete every repeat kind as the phone does
- *(gate)* check a reshaped repeat against its repeat row, and tidy the matrix and docs
- *(core)* refuse writing a repeat without 2Do's JSON metadata
- *(core)* close gate holes in repeats without a due, saves that move, and closed parents
- *(core)* refuse creating parents, items and repeats until verified
- *(core)* keep an existing series id when setting a repeat

## [0.1.1](https://github.com/bwilczynski/twydo/compare/v0.1.0...v0.1.1) - 2026-11-03

### Fixed

- *(tui)* wait for saves to pause before the after-edit sync
- *(tui)* keep the selection when a repeat completion is refused
- *(tui)* keep the cursor on its row when completing a repeating task

## [0.1.0](https://github.com/bwilczynski/twydo/releases/tag/v0.1.0) - 2026-11-03

### Added

- *(tui)* offer to stop a running sync when a save is blocked
- *(tdo)* wait briefly for the vdir lock and stop a sync to save
- *(tui)* confirm before completing a parent with open items
- *(tui)* movement keys scroll the Details pane when it has focus
- *(tui)* the details pane lists a parent's tasks
- *(tui)* edit notes in $EDITOR
- *(tui)* edit a task in a form
- *(tui)* edit form state
- *(tui)* move a task to another list
- *(tui)* toggle done, due shortcuts, delete, undo and redo
- *(tdo)* a writer for TUI operations
- *(sync)* close a conflict by keeping the task as it is now
- *(tui)* sync status, :sync and conflict resolution
- *(tdo)* sync in the background after each write
- *(sync)* resolve conflicts by keeping either version
- *(sync)* handle emptied collections without losing tasks
- *(sync)* confirm journal entries and catch delete-versus-edit
- *(sync)* serialized sync runner with backoff and status
- *(sync)* conflict hook that keeps both versions
- *(store)* mark journal entries synced and prune them
- *(tdo)* tdo op commands and journal recovery at startup
- *(core)* write gate driven by the compatibility matrix
- *(core)* embedded matrix with iphone_baseline column; write mode config
- *(tui)* terminal loop with live reload
- *(tui)* three-pane rendering with ANSI theming
- *(tui)* app state and vim-style navigation
- compatibility matrix, tdo check and export-json

### Fixed

- *(sync)* honor stops before runner initialization finishes
- *(sync)* a pass begun before a stop never starts vdirsyncer
- *(sync)* address PR review of stopping a sync
- *(sync)* close review gaps in stopping a sync
- *(sync)* hold off new syncs until the stopping save is done
- *(tui)* open and show the stop question while a sync holds the vdir
- *(tdo)* check uses the built-in matrix unless --matrix is given
- *(tui)* dropping a pending x also clears its confirmation question
- *(tui)* use the singular for a family of one item
- *(tui)* the clock guard drops only keys that act on the selected task
- *(tui)* a key never lands on a task the clock moved under the cursor
- *(tui)* the details pane offers Enter only where it expands
- *(tui)* pending keys, date keys and reload errors around writes
- *(tui)* undo, redo and stale messages name the task
- *(tui)* the edit form trims titles and ignores a repeat of the same number
- *(tui)* the move picker scrolls to keep the selected list visible
- *(tui)* success messages clear after five seconds
- *(tui)* a write while a sync runs is refused instead of freezing the UI
- *(tui)* a form saves against the version it opened on
- *(tui)* pasted text fills a form field and never runs as keys
- *(tui)* overlays swallow keys that write
- *(tui)* address review of layout, theme and focus changes
- *(tui)* improve responsive layout, theme styling and pane focus
- *(sync)* a failed sync of a list drops its auto-force evidence
- *(sync)* an unreadable manifest never stops a sync
- *(sync)* check the task before resolving a conflict as already in place
- *(sync)* auto-force an emptied list only when the journal accounts for every task
- *(tui)* sync after a resolve only when it worked and after_edit is on
- *(sync)* let vdirsyncer hold its own vdir lock; pass the vdir to the hook
- *(sync)* keep deletions and settle late server changes in reconcile
- *(sync)* word the forced-list message accurately and only for automatic forces
- *(sync)* keep deletions behind held conflicts and record delete conflicts once
- *(store)* clearer errors for a missing vdir; correct moved-vdir docs
- *(tdo)* hold the reader lock while tdo op loads its snapshot
- *(store)* keep journal and lock per vdir
- readers load the vdir under the shared lock
- *(tui)* stop reload loop that reset the sidebar cursor
- *(tui)* show load errors, one sidebar order, per-row overdue red
- *(check)* report blocked open tasks and fail the gate on them
- gate fails on parse errors and unverified modifiers
