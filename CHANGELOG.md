# Changelog

All notable changes to FlintTrade will be documented in this file.
Format: [Keep a Changelog](https://keepachangelog.com/).
Versioning: [Semantic Versioning](https://semver.org/).

## 0.1.0 (2027-01-02)


### Added

* a safety notice can hold new Live orders at one broker ([#852](https://github.com/churtlabs/FlintTrade/issues/852)) ([1240c75](https://github.com/churtlabs/FlintTrade/commit/1240c75b66cc5f50f74084fd0f97fa1059e35655))
* **agent:** ask whether to hold, leave or tighten an open trade ([#786](https://github.com/churtlabs/FlintTrade/issues/786)) ([1a36a11](https://github.com/churtlabs/FlintTrade/commit/1a36a11158087ed032786d520347ca00b947f64c))
* **agent:** start and stop the Practice agent without Python ([#833](https://github.com/churtlabs/FlintTrade/issues/833)) ([ca0c262](https://github.com/churtlabs/FlintTrade/commit/ca0c262f56cf1f315e1234b6ecdcd09665f18c69))
* **agent:** test overnight which of a strategy's trades to take ([#792](https://github.com/churtlabs/FlintTrade/issues/792)) ([d247157](https://github.com/churtlabs/FlintTrade/commit/d2471572b5dcb66c4217723a4b4cbcd0461b8f40))
* **agent:** the forecaster, chooser, reader and overnight run ([#760](https://github.com/churtlabs/FlintTrade/issues/760)) ([e09fb44](https://github.com/churtlabs/FlintTrade/commit/e09fb448981e707b2958bc13ac64d7eb89ae5caa))
* **ai:** any AI provider, index options for the Practice agent, and an AI that helps ([#847](https://github.com/churtlabs/FlintTrade/issues/847)) ([ebd9e2d](https://github.com/churtlabs/FlintTrade/commit/ebd9e2dd302a6131adee320000fdf5c579e13d7a))
* **ai:** write an ONNX copy and manifest beside saved tabular models ([#588](https://github.com/churtlabs/FlintTrade/issues/588)) ([2db0c50](https://github.com/churtlabs/FlintTrade/commit/2db0c50670ff61f756c26fda4b8acb99ce4a78a5))
* arbitrage between a share and its future, with Practice orders ([#825](https://github.com/churtlabs/FlintTrade/issues/825)) ([19c6d91](https://github.com/churtlabs/FlintTrade/commit/19c6d9179d7921fdbeb25df832fe2e25c60c4f0c))
* **automation:** run the cron manager's rules and the post-market report on flinttrade-automation ([#563](https://github.com/churtlabs/FlintTrade/issues/563)) ([631deca](https://github.com/churtlabs/FlintTrade/commit/631deca68c9e0610051a96cf1300427090962a96))
* **automation:** scan alerts that notify on new matches during market hours ([#564](https://github.com/churtlabs/FlintTrade/issues/564)) ([981a472](https://github.com/churtlabs/FlintTrade/commit/981a47257cea70a7151f5f74d2ebb36d1854c5ce))
* **backtest:** charge an exchange-traded fund its own transaction tax ([#741](https://github.com/churtlabs/FlintTrade/issues/741)) ([a274152](https://github.com/churtlabs/FlintTrade/commit/a2741524e1d00c420a408b88f1f2deb16e35c4a3))
* **backtest:** charge the broker's own price and never trade in a quiet minute ([#731](https://github.com/churtlabs/FlintTrade/issues/731)) ([4c1d6ea](https://github.com/churtlabs/FlintTrade/commit/4c1d6eabef40b39befe14a073c375b1ca74a8fe5))
* **backtest:** count MTF interest and crypto funding, and settle options of their own time ([#851](https://github.com/churtlabs/FlintTrade/issues/851)) ([d433c4f](https://github.com/churtlabs/FlintTrade/commit/d433c4ff791acd42f84614c3a5339eea1a3c2d9f))
* **backtest:** exact decimal money on the tick ([#602](https://github.com/churtlabs/FlintTrade/issues/602)) ([16e3e4b](https://github.com/churtlabs/FlintTrade/commit/16e3e4be37a031a256b684aa2c44decad5e969ba))
* **backtest:** honest backtests, proof against luck, scanner lists and AI job choice ([#715](https://github.com/churtlabs/FlintTrade/issues/715)) ([9f462b9](https://github.com/churtlabs/FlintTrade/commit/9f462b954b6f8f2bb199e0b2f74f03f91059b14d))
* **backtest:** ready strategies with honest results, and tests of option strategies ([#856](https://github.com/churtlabs/FlintTrade/issues/856)) ([111ec8a](https://github.com/churtlabs/FlintTrade/commit/111ec8a22fb251617ccee436df548354bfbc4acb))
* **backtest:** run a strategy file on the honest replay ([#737](https://github.com/churtlabs/FlintTrade/issues/737)) ([926e0d0](https://github.com/churtlabs/FlintTrade/commit/926e0d062f89bd32bf5c16d397f5b9503f3c8a4a))
* **brokers:** check new Delta Exchange orders in the account's own money ([#806](https://github.com/churtlabs/FlintTrade/issues/806)) ([e1a6c26](https://github.com/churtlabs/FlintTrade/commit/e1a6c26dc396899e5dc303f8e3f987d7455ce8c4))
* **brokers:** count Upstox's own order limits and close everything on Upstox ([#695](https://github.com/churtlabs/FlintTrade/issues/695)) ([676e48f](https://github.com/churtlabs/FlintTrade/commit/676e48f89da05ce15950638faace09659f4e6fee))
* **brokers:** decode Dhan's live feed in the Rust core ([#541](https://github.com/churtlabs/FlintTrade/issues/541)) ([23e406f](https://github.com/churtlabs/FlintTrade/commit/23e406f71d1f1d6af1f17dbae495c73b41653cbc))
* **brokers:** estimate what a broker lent on funded shares, and a day's interest ([#817](https://github.com/churtlabs/FlintTrade/issues/817)) ([0fac00a](https://github.com/churtlabs/FlintTrade/commit/0fac00a4447d767eebc2a2388ff161ea4308ff28))
* **brokers:** explain why Dhan or Kotak Neo refused an order ([#797](https://github.com/churtlabs/FlintTrade/issues/797)) ([1809599](https://github.com/churtlabs/FlintTrade/commit/1809599f5ac10693467770a6d5d941891ce99be1))
* **brokers:** leave stops and targets with the broker for days ([#801](https://github.com/churtlabs/FlintTrade/issues/801)) ([4f57180](https://github.com/churtlabs/FlintTrade/commit/4f57180513b51b4547db3e82278b17961cafe90e))
* **brokers:** let Dhan hold a daily loss exit, and an entry's stop, target and trail ([#815](https://github.com/churtlabs/FlintTrade/issues/815)) ([8c65512](https://github.com/churtlabs/FlintTrade/commit/8c655124ea90d22d3f9ec5b5148ed45cf5e41b50))
* **brokers:** read a basket's margin with its hedge, and trade funded shares at Upstox and Kotak Neo ([#816](https://github.com/churtlabs/FlintTrade/issues/816)) ([2da49fd](https://github.com/churtlabs/FlintTrade/commit/2da49fd4d29df1537601287edd8a47c346c2af1a))
* **brokers:** read accounts at seven more brokers in Rust ([#727](https://github.com/churtlabs/FlintTrade/issues/727)) ([3338167](https://github.com/churtlabs/FlintTrade/commit/3338167927673430fb45cdd0851ac97798d3e756))
* **brokers:** read Dhan orders, positions, holdings, trades and funds in Rust ([#542](https://github.com/churtlabs/FlintTrade/issues/542)) ([69cd8b8](https://github.com/churtlabs/FlintTrade/commit/69cd8b8e3641cee1f08b94cdb832e145023a2d2d))
* **brokers:** read INDmoney and Delta accounts in the Rust core ([#548](https://github.com/churtlabs/FlintTrade/issues/548)) ([b2edfe5](https://github.com/churtlabs/FlintTrade/commit/b2edfe523ca35291f34f65af93ddea700f0ec877))
* **brokers:** read Kotak Neo orders, trades, positions, holdings and limits in Rust ([#543](https://github.com/churtlabs/FlintTrade/issues/543)) ([a847d7c](https://github.com/churtlabs/FlintTrade/commit/a847d7c9d68716cad9fdbc4f961fbd41ee99e932))
* **brokers:** read Upstox and Groww orders, trades, positions, holdings and funds in Rust ([#545](https://github.com/churtlabs/FlintTrade/issues/545)) ([073b6e6](https://github.com/churtlabs/FlintTrade/commit/073b6e6fbba33a5d96d72e97bf2a4bda00dcb9d1))
* **brokers:** say what changed at the broker, and approve selling shares ([#796](https://github.com/churtlabs/FlintTrade/issues/796)) ([5c4e502](https://github.com/churtlabs/FlintTrade/commit/5c4e502b7d5b050be1cbaeb02b57e9e17a52099e))
* **brokers:** sign in to Upstox and read its accounts in Rust ([#720](https://github.com/churtlabs/FlintTrade/issues/720)) ([a244acc](https://github.com/churtlabs/FlintTrade/commit/a244acc7df271544ac9b380d22be4b5951831617))
* **brokers:** Upstox order writes behind the order gate ([#622](https://github.com/churtlabs/FlintTrade/issues/622)) ([3ca6b02](https://github.com/churtlabs/FlintTrade/commit/3ca6b02589f6f98c1f3c9a7745cf1611ea7cbe6c))
* **brokers:** work out the day's loss at four more brokers, and hear of order changes ([#813](https://github.com/churtlabs/FlintTrade/issues/813)) ([0522859](https://github.com/churtlabs/FlintTrade/commit/05228599e0252d6237460879e2add1014fb4af9c))
* **brokers:** write Live orders to Dhan, Groww, INDmoney and Kotak Neo in Rust, with Live still locked ([#790](https://github.com/churtlabs/FlintTrade/issues/790)) ([540514f](https://github.com/churtlabs/FlintTrade/commit/540514f1b571bc1101a8d62f567f00b2388102ee))
* **brokers:** write Live orders to Zerodha, TradeSmart and Delta Exchange in Rust, with Live still locked ([#765](https://github.com/churtlabs/FlintTrade/issues/765)) ([22738a9](https://github.com/churtlabs/FlintTrade/commit/22738a9181bf2f9a0388885896535e4662fbcb28))
* **chart:** trade from the chart ([#483](https://github.com/churtlabs/FlintTrade/issues/483)) ([7220d33](https://github.com/churtlabs/FlintTrade/commit/7220d33c9ac43a047088eb3a200d8576ef4887f6))
* close a Practice position at a stop, a target or a time, whole or in part ([#843](https://github.com/churtlabs/FlintTrade/issues/843)) ([7111c7c](https://github.com/churtlabs/FlintTrade/commit/7111c7ca97c9179f7fabf2eeeef9c8322f3c30cb))
* commodities on the desk, with Practice orders ([#823](https://github.com/churtlabs/FlintTrade/issues/823)) ([a396a67](https://github.com/churtlabs/FlintTrade/commit/a396a676531783d5d46483a823b4bb2296b264d1))
* **core:** account rules (the Ditto replacement) as pure Rust ([#625](https://github.com/churtlabs/FlintTrade/issues/625)) ([11f0f2f](https://github.com/churtlabs/FlintTrade/commit/11f0f2f449ab991162fb3fd87966fb07174a5be1))
* **core:** add currency charges and past expiry days by date ([#728](https://github.com/churtlabs/FlintTrade/issues/728)) ([0fae78c](https://github.com/churtlabs/FlintTrade/commit/0fae78c3fbe632ab4d8235b9e4f043a665b1d8db))
* **core:** add flinttrade-core's market codes, IST time and the WebAssembly build ([#503](https://github.com/churtlabs/FlintTrade/issues/503)) ([78b3fa6](https://github.com/churtlabs/FlintTrade/commit/78b3fa6540dfe1f1eda6aec68a8509489e233fdb))
* **core:** cron schedules, the cron gate and market-calendar reads in the Rust core ([#556](https://github.com/churtlabs/FlintTrade/issues/556)) ([271f3b5](https://github.com/churtlabs/FlintTrade/commit/271f3b5224b4655718c970941da96b98a806b887))
* **core:** estimate past settlement levels and accept newer rule tables ([#761](https://github.com/churtlabs/FlintTrade/issues/761)) ([9c5e413](https://github.com/churtlabs/FlintTrade/commit/9c5e413cabdf3da45d3fd2ec3746f13c0e3f2f59))
* **core:** historical-data maths in the Rust core ([#557](https://github.com/churtlabs/FlintTrade/issues/557)) ([c25d4ca](https://github.com/churtlabs/FlintTrade/commit/c25d4caeb4769a464835d0c945bd13cd93789a90))
* **core:** option-chain analytics in the Rust core ([#558](https://github.com/churtlabs/FlintTrade/issues/558)) ([75200af](https://github.com/churtlabs/FlintTrade/commit/75200afc4ab3526ca88164c284daf8a22aa31838))
* **core:** order gate with the one-shot SafetyContext ([#620](https://github.com/churtlabs/FlintTrade/issues/620)) ([0ef3f31](https://github.com/churtlabs/FlintTrade/commit/0ef3f31983c997743d805e24801bd96fed58e7b0))
* **core:** order-safety layers as pure Rust rules, matched to the engine ([#617](https://github.com/churtlabs/FlintTrade/issues/617)) ([edb6019](https://github.com/churtlabs/FlintTrade/commit/edb6019559d039ccf5c4d52ddb4595bf2a0dac6a))
* **core:** Phase 1 pure logic in flinttrade-core with Python bindings ([#522](https://github.com/churtlabs/FlintTrade/issues/522)) ([4c1255d](https://github.com/churtlabs/FlintTrade/commit/4c1255dee815870d71a10581b373b903dcaedc65))
* **core:** Practice fill rules as pure Rust, matched to the sandbox ([#623](https://github.com/churtlabs/FlintTrade/issues/623)) ([d0b47c9](https://github.com/churtlabs/FlintTrade/commit/d0b47c9d3db2c060f3cba2fa5357ac7695b2afd9))
* **core:** pre-trade order guards as pure Rust rules ([#618](https://github.com/churtlabs/FlintTrade/issues/618)) ([687ec47](https://github.com/churtlabs/FlintTrade/commit/687ec47f254bb18a5a9106c3e370833493595bc2))
* **core:** warn outside NSE's daily range and closing band on futures ([#740](https://github.com/churtlabs/FlintTrade/issues/740)) ([a3910ac](https://github.com/churtlabs/FlintTrade/commit/a3910ac0359201cadaa544de487e9fd2e0fc5163))
* crypto futures in Practice, with funding and liquidation ([#826](https://github.com/churtlabs/FlintTrade/issues/826)) ([0c19fda](https://github.com/churtlabs/FlintTrade/commit/0c19fdaa1dcd56b0e0851a00b5a55b31a3ce4002))
* currency futures and options on the desk, with Practice orders ([#824](https://github.com/churtlabs/FlintTrade/issues/824)) ([91de3cd](https://github.com/churtlabs/FlintTrade/commit/91de3cda2bd64d8dce4989d97fb238baa832b8ff))
* **datasets:** build trading datasets and port the signal features ([#586](https://github.com/churtlabs/FlintTrade/issues/586)) ([823d0c0](https://github.com/churtlabs/FlintTrade/commit/823d0c044d1dc51308396add8a1097eaeda0b79a))
* delete everything, safety notices, a package list, and update try-outs ([#841](https://github.com/churtlabs/FlintTrade/issues/841)) ([95a061d](https://github.com/churtlabs/FlintTrade/commit/95a061d903d4af918be4f2f1a559cc4681915fc1))
* **desk:** a Market choice for options that sends a limit past the best price ([#705](https://github.com/churtlabs/FlintTrade/issues/705)) ([7db8fd0](https://github.com/churtlabs/FlintTrade/commit/7db8fd0525d6b8490a4a6ab1e4992000ac78d655))
* **desk:** a new look for the desk, and one shared app for every NSH platform ([#676](https://github.com/churtlabs/FlintTrade/issues/676)) ([d3e0a9d](https://github.com/churtlabs/FlintTrade/commit/d3e0a9d82102e933d51e9575168d5c042328d70d))
* **desk:** a stop and target with a Live order, and the margin a basket needs ([#822](https://github.com/churtlabs/FlintTrade/issues/822)) ([c884b8e](https://github.com/churtlabs/FlintTrade/commit/c884b8e89bc189127a1958ded3add0d11af9d43c))
* **desk:** add an Agent widget for the Practice agent ([#747](https://github.com/churtlabs/FlintTrade/issues/747)) ([a433c8e](https://github.com/churtlabs/FlintTrade/commit/a433c8e42ebf3d05fa4b28f811315085597078e4))
* **desk:** add Company, Scanner and Morning brief panes and the Overnight page ([#787](https://github.com/churtlabs/FlintTrade/issues/787)) ([1cbe5fe](https://github.com/churtlabs/FlintTrade/commit/1cbe5fe652d0bac9a6befd6a23e95f58308cc7ab))
* **desk:** add crypto limit and stop orders in Practice and price alerts at any hour ([#832](https://github.com/churtlabs/FlintTrade/issues/832)) ([8e79feb](https://github.com/churtlabs/FlintTrade/commit/8e79feb5cdd01005e45c33962d74db331717e956))
* **desk:** add Delta Exchange options in Practice and a volatility surface ([#834](https://github.com/churtlabs/FlintTrade/issues/834)) ([6cfd5c8](https://github.com/churtlabs/FlintTrade/commit/6cfd5c8e8536703eef8a5e29f3b64bf6b59034aa))
* **desk:** add Practice mode that reads the engine's Practice account ([#578](https://github.com/churtlabs/FlintTrade/issues/578)) ([d2e666d](https://github.com/churtlabs/FlintTrade/commit/d2e666da6eb9f1068c76bdfe957da1def1b23818))
* **desk:** Assistant chat with Studio, streamed, no tools ([#582](https://github.com/churtlabs/FlintTrade/issues/582)) ([86c6275](https://github.com/churtlabs/FlintTrade/commit/86c627594382878c3ae7aebeb174546f7bebf047))
* **desk:** bundle Barlow and Geist Mono and choose typefaces in Settings ([#553](https://github.com/churtlabs/FlintTrade/issues/553)) ([54bbc2f](https://github.com/churtlabs/FlintTrade/commit/54bbc2fce4045c63b249ee706fc2db72d4e9e27a))
* **desk:** cancel, close and cost an order, and build the Live side, still locked ([#798](https://github.com/churtlabs/FlintTrade/issues/798)) ([8009851](https://github.com/churtlabs/FlintTrade/commit/8009851e366b5ed3639235ca7e5edc3f70a3c7d7))
* **desk:** change your password, PIN, authenticator and Practice money in Settings ([#863](https://github.com/churtlabs/FlintTrade/issues/863)) ([7ee6ed7](https://github.com/churtlabs/FlintTrade/commit/7ee6ed75abf768caf591ac1624c69d5a1794a63b))
* **desk:** chart tools, replay of a past day, and Practice orders from the chart ([#840](https://github.com/churtlabs/FlintTrade/issues/840)) ([b8c52ad](https://github.com/churtlabs/FlintTrade/commit/b8c52ad539183b0530aa9fbb08ba094385a031c5))
* **desk:** connect the AI model that checks AI orders, and add overnight risk and covered calls ([#812](https://github.com/churtlabs/FlintTrade/issues/812)) ([3c3b173](https://github.com/churtlabs/FlintTrade/commit/3c3b1732d50e8708f96384707b950ac85ac4814f))
* **desk:** Dhan's own daily loss exit, shares bought on a loan, and moves around results ([#820](https://github.com/churtlabs/FlintTrade/issues/820)) ([69ff047](https://github.com/churtlabs/FlintTrade/commit/69ff047d8236e13c87ddc7d9e3fd2ac166106552))
* **desk:** edit strategies as blocks or as code ([#759](https://github.com/churtlabs/FlintTrade/issues/759)) ([18a4d76](https://github.com/churtlabs/FlintTrade/commit/18a4d76d325aad4883d5a0cca802f81288dcc792))
* **desk:** every desk screen and window drawn by NSH ([#646](https://github.com/churtlabs/FlintTrade/issues/646)) ([0f3cbd5](https://github.com/churtlabs/FlintTrade/commit/0f3cbd58474e7d2eb7400b39296ecacff344665d))
* **desk:** ex-days with the last day to buy, results days and IPOs ([#821](https://github.com/churtlabs/FlintTrade/issues/821)) ([6317439](https://github.com/churtlabs/FlintTrade/commit/631743983ae3a2a5e2388591c035e427ea5f238b))
* **desk:** find, watch and chart any NSE or BSE share ([#718](https://github.com/churtlabs/FlintTrade/issues/718)) ([52fecb2](https://github.com/churtlabs/FlintTrade/commit/52fecb26ccaa37856ac610f0862af2e90a980797))
* **desk:** GPUI toolkit spike with chart, option chain and demo order panel ([#502](https://github.com/churtlabs/FlintTrade/issues/502)) ([a989a45](https://github.com/churtlabs/FlintTrade/commit/a989a45c1f8489a0416642481e8a9018ed5ef8cc))
* **desk:** guide a new user through setting the desk up ([#743](https://github.com/churtlabs/FlintTrade/issues/743)) ([f43d274](https://github.com/churtlabs/FlintTrade/commit/f43d27413a637ad445babbcc9227ba77bb4fb487))
* **desk:** heatmap by sector and size, crypto charges and surface, and the MTF list ([#842](https://github.com/churtlabs/FlintTrade/issues/842)) ([68746df](https://github.com/churtlabs/FlintTrade/commit/68746df1cb064e058029bfa6dc5a8ced14f9ddb9))
* **desk:** import strategies from other platforms ([#753](https://github.com/churtlabs/FlintTrade/issues/753)) ([4469d1b](https://github.com/churtlabs/FlintTrade/commit/4469d1b366b20caa12714cedbc943dd38a7dadc4))
* **desk:** installers without Python, backup from the app and problem reports ([#754](https://github.com/churtlabs/FlintTrade/issues/754)) ([d769a56](https://github.com/churtlabs/FlintTrade/commit/d769a567df93a4784ce50fb0b16d2f188455eaf4))
* **desk:** layout templates, widgets panel, scalper widget with hotkeys and sounds (Demo) ([#566](https://github.com/churtlabs/FlintTrade/issues/566)) ([f022f1d](https://github.com/churtlabs/FlintTrade/commit/f022f1dc85bb76ce9730b0aaf20c06fcc8297183))
* **desk:** let an AI draft a strategy the desk can't read itself ([#771](https://github.com/churtlabs/FlintTrade/issues/771)) ([8c79de3](https://github.com/churtlabs/FlintTrade/commit/8c79de3b2390f8c071b6dfd985114e45c87819b5))
* **desk:** list runs, adoptions, model files and retraining in the Evaluation window ([#593](https://github.com/churtlabs/FlintTrade/issues/593)) ([11ae5e9](https://github.com/churtlabs/FlintTrade/commit/11ae5e91392639a0b0461b37dd5881b3d3dc71e6))
* **desk:** list the Settings sections down the window's side ([#750](https://github.com/churtlabs/FlintTrade/issues/750)) ([924cf4c](https://github.com/churtlabs/FlintTrade/commit/924cf4cb740b2c73a2338d2a1373910da91aed8e))
* **desk:** live open interest widget with change counted from the first figures of the day ([#616](https://github.com/churtlabs/FlintTrade/issues/616)) ([ef7c1c7](https://github.com/churtlabs/FlintTrade/commit/ef7c1c714e28a8fcfe2008312c994479bc2707b4))
* **desk:** live option chain and market depth from the engine's price stream ([#615](https://github.com/churtlabs/FlintTrade/issues/615)) ([30abb52](https://github.com/churtlabs/FlintTrade/commit/30abb525c6e15b2ae98e3c73d5559bc69d260cc3))
* **desk:** live prices in the chart and watchlists from the engine's price stream ([#613](https://github.com/churtlabs/FlintTrade/issues/613)) ([d168582](https://github.com/churtlabs/FlintTrade/commit/d16858251ee58de4368e8823248be019bbb3c2c7))
* **desk:** lock the desk with FlintTrade's PIN ([#551](https://github.com/churtlabs/FlintTrade/issues/551)) ([8ce6261](https://github.com/churtlabs/FlintTrade/commit/8ce6261944ba4f45fc8f1f9dcfb2974eaa89c271))
* **desk:** main window shell on NSH behind --nsh-shell ([#629](https://github.com/churtlabs/FlintTrade/issues/629)) ([6dd6c09](https://github.com/churtlabs/FlintTrade/commit/6dd6c0962a006ee25fa879fc06f326165f43cc85))
* **desk:** model signals on the chart and option chain ([#657](https://github.com/churtlabs/FlintTrade/issues/657)) ([5176214](https://github.com/churtlabs/FlintTrade/commit/5176214456aead562d5c5f40c00fead9968b7e80))
* **desk:** native desk shell in Demo ([#549](https://github.com/churtlabs/FlintTrade/issues/549)) ([109fa30](https://github.com/churtlabs/FlintTrade/commit/109fa3000f84f75037434d5ae387cfcbe64dd1d8))
* **desk:** native Journal window over the engine link ([#574](https://github.com/churtlabs/FlintTrade/issues/574)) ([f2f28e0](https://github.com/churtlabs/FlintTrade/commit/f2f28e09b3be067fe1c40f7221911a043bf7fbc3))
* **desk:** native Settings panel and profile menu ([#572](https://github.com/churtlabs/FlintTrade/issues/572)) ([90c17b5](https://github.com/churtlabs/FlintTrade/commit/90c17b563939c61b84a4497b902dd5c891879357))
* **desk:** notice history, safety alert and futures basis ([#571](https://github.com/churtlabs/FlintTrade/issues/571)) ([15fa130](https://github.com/churtlabs/FlintTrade/commit/15fa130e880f5ac09ee237aae53c4680368d4ee3))
* **desk:** open interest, straddle and depth widgets (Demo) ([#567](https://github.com/churtlabs/FlintTrade/issues/567)) ([87c9071](https://github.com/churtlabs/FlintTrade/commit/87c90717cf74c47ad8192ec847989f688d2512c7))
* **desk:** option chain table as an NSH screen ([#607](https://github.com/churtlabs/FlintTrade/issues/607)) ([284b061](https://github.com/churtlabs/FlintTrade/commit/284b06120f1d07b57a6b9aca6eb26b249cfc7e8d))
* **desk:** option chain, basket, payoff and strategy tools (Demo) ([#570](https://github.com/churtlabs/FlintTrade/issues/570)) ([12cc3be](https://github.com/churtlabs/FlintTrade/commit/12cc3be66e1c345c54d100c489fa88031ba9d003))
* **desk:** order every share and option, and look after FlintTrade from Settings ([#773](https://github.com/churtlabs/FlintTrade/issues/773)) ([ad48268](https://github.com/churtlabs/FlintTrade/commit/ad482683906c07477a643de0949b4c38abcfaec3))
* **desk:** order flow, notices read aloud and linked crosshairs ([#829](https://github.com/churtlabs/FlintTrade/issues/829)) ([54a000a](https://github.com/churtlabs/FlintTrade/commit/54a000aa80fed023b935b72edd8b8a5bc2c0baa1))
* **desk:** order ladder, orders in parts and your own limit price in Practice ([#828](https://github.com/churtlabs/FlintTrade/issues/828)) ([e5d7179](https://github.com/churtlabs/FlintTrade/commit/e5d717916dc9fc72e15c46ae325f1f714eafa0c1))
* **desk:** past prices, broker charges, ready strategies and option strategy tests ([#858](https://github.com/churtlabs/FlintTrade/issues/858)) ([ad87b7d](https://github.com/churtlabs/FlintTrade/commit/ad87b7d2c5ecab89d9ebb34119fda28c82f9e56c))
* **desk:** positions, orders, watchlists, heatmap and news widgets (Demo) ([#568](https://github.com/churtlabs/FlintTrade/issues/568)) ([0cf54b6](https://github.com/churtlabs/FlintTrade/commit/0cf54b67b83f756bf708491900140dfc02f9a80a))
* **desk:** read model evaluations and adoptions in an Evaluation window ([#589](https://github.com/churtlabs/FlintTrade/issues/589)) ([0d2dcea](https://github.com/churtlabs/FlintTrade/commit/0d2dceac604ff66fc5172505e3d754a9a89d0ad4))
* **desk:** read the engine over localhost and fill Settings &gt; System ([#573](https://github.com/churtlabs/FlintTrade/issues/573)) ([c75735a](https://github.com/churtlabs/FlintTrade/commit/c75735ab841441b95783b89c3fe9de16456bf0e6))
* **desk:** read the engine's automation in an Automation window ([#577](https://github.com/churtlabs/FlintTrade/issues/577)) ([2334238](https://github.com/churtlabs/FlintTrade/commit/23342388482d03ff9b509e956d806dec8118753a))
* **desk:** read the engine's data in Settings &gt; Data ([#576](https://github.com/churtlabs/FlintTrade/issues/576)) ([b3c45ed](https://github.com/churtlabs/FlintTrade/commit/b3c45edd61bf16935c8181aa92ab807e2dfa6cf1))
* **desk:** read-only Brokers section in Settings ([#575](https://github.com/churtlabs/FlintTrade/issues/575)) ([393f663](https://github.com/churtlabs/FlintTrade/commit/393f663232f703c057a500c61d9d6cebe17975e7))
* **desk:** rebalance shares to a list, close a group of positions together, and check the decision model's files ([#819](https://github.com/churtlabs/FlintTrade/issues/819)) ([e8d1f75](https://github.com/churtlabs/FlintTrade/commit/e8d1f7532db181b2c69c311a1f2760bf79aca75b))
* **desk:** redraw the whole desk and add a Portfolio widget ([#729](https://github.com/churtlabs/FlintTrade/issues/729)) ([be3f00f](https://github.com/churtlabs/FlintTrade/commit/be3f00ffcdc3a3de54eb4e2ab1ab0b4144d5eb73))
* **desk:** run the pinned Unsloth Studio from a Studio window ([#581](https://github.com/churtlabs/FlintTrade/issues/581)) ([379faae](https://github.com/churtlabs/FlintTrade/commit/379faaeea63edff8ef690c09e6b2bd85bc26c588))
* **desk:** send Practice orders through the shared order route ([#614](https://github.com/churtlabs/FlintTrade/issues/614)) ([f758bb8](https://github.com/churtlabs/FlintTrade/commit/f758bb8a6cac17a655a134bb1976d98b495c57fd))
* **desk:** Settings window, close to tray, guarded quit and GPU check ([#552](https://github.com/churtlabs/FlintTrade/issues/552)) ([b171b67](https://github.com/churtlabs/FlintTrade/commit/b171b67822ad1bb4f4e9229c7069523ff2bc2358))
* **desk:** show and leave stops your broker keeps for days ([#807](https://github.com/churtlabs/FlintTrade/issues/807)) ([8cb4ec3](https://github.com/churtlabs/FlintTrade/commit/8cb4ec3b7d807115ee8c53f1fcd3dbc8d3dd8fc2))
* **desk:** show changes at the broker, approve share sales and journal Live trades ([#800](https://github.com/churtlabs/FlintTrade/issues/800)) ([4c2a57d](https://github.com/churtlabs/FlintTrade/commit/4c2a57d03de04c45b48417a5d9198e1efdca69cd))
* **desk:** show options on any index or NSE stock ([#725](https://github.com/churtlabs/FlintTrade/issues/725)) ([ee08a64](https://github.com/churtlabs/FlintTrade/commit/ee08a64aa3586da1719d5e1a930b8814332a8619))
* **desk:** sign in to a broker from the desk ([#739](https://github.com/churtlabs/FlintTrade/issues/739)) ([08394b4](https://github.com/churtlabs/FlintTrade/commit/08394b403283bd559862cec95f52728e8c70474f))
* **desk:** trade later option expiries, and keep buttons still while prices move ([#802](https://github.com/churtlabs/FlintTrade/issues/802)) ([f266b39](https://github.com/churtlabs/FlintTrade/commit/f266b3981212cb75a937f1fa240360a7bd069982))
* **desk:** train models in Studio from the desk ([#587](https://github.com/churtlabs/FlintTrade/issues/587)) ([fb66d04](https://github.com/churtlabs/FlintTrade/commit/fb66d046b9c4a9e64814196b1c69819cbdf7657d))
* **desk:** unsigned installers and SHA256SUMS for Windows, Linux and macOS ([#655](https://github.com/churtlabs/FlintTrade/issues/655)) ([b0c707a](https://github.com/churtlabs/FlintTrade/commit/b0c707a02e2f635043938f11e36d5d951df632aa))
* **desk:** utility, safety and automation widgets (Demo) ([#569](https://github.com/churtlabs/FlintTrade/issues/569)) ([2aa2857](https://github.com/churtlabs/FlintTrade/commit/2aa2857b2911319c58ba68aa49111b359b32c80e))
* **engine:** ask the decision model in Unsloth Studio about new orders ([#678](https://github.com/churtlabs/FlintTrade/issues/678)) ([d7921a4](https://github.com/churtlabs/FlintTrade/commit/d7921a4ba90e8ee7ca93dee478c03f7276f1bc80))
* **engine:** estimate an order's charges and keep the user's own brokerage ([#793](https://github.com/churtlabs/FlintTrade/issues/793)) ([ec8a57f](https://github.com/churtlabs/FlintTrade/commit/ec8a57fe359a9470ec18d72363b30016384f34cd))
* **engine:** keep the Rust Practice book in the saved account ([#690](https://github.com/churtlabs/FlintTrade/issues/690)) ([77005fb](https://github.com/churtlabs/FlintTrade/commit/77005fb8b49e4965fd4e10e02a6f5f49461e6f59))
* **engine:** let one AI trade Live on one account until a chosen day ([#710](https://github.com/churtlabs/FlintTrade/issues/710)) ([1efe255](https://github.com/churtlabs/FlintTrade/commit/1efe255bc459da0f110229d0d342d4a3d6e91861))
* **engine:** losing Live trades in a row pause Live entries ([#709](https://github.com/churtlabs/FlintTrade/issues/709)) ([2d04646](https://github.com/churtlabs/FlintTrade/commit/2d04646fe6647e70ef64975750d714a3b853adbf))
* **engine:** observe-only Rust shadow of the order safety check ([#621](https://github.com/churtlabs/FlintTrade/issues/621)) ([a961334](https://github.com/churtlabs/FlintTrade/commit/a961334b0577c78bfdcb01bd9b7b0377e832933a))
* **engine:** one order size limit in lots, read from the broker's contract file ([#686](https://github.com/churtlabs/FlintTrade/issues/686)) ([b39bff3](https://github.com/churtlabs/FlintTrade/commit/b39bff360e8af9d6c75f722f7cf00c6502405602))
* **engine:** one stop for a group of Practice positions ([#814](https://github.com/churtlabs/FlintTrade/issues/814)) ([e3f523b](https://github.com/churtlabs/FlintTrade/commit/e3f523b23acc26efefa90affca65decfce045836))
* **engine:** order, mode, kill-switch and Practice routes in Rust ([#659](https://github.com/churtlabs/FlintTrade/issues/659)) ([1c7b1a5](https://github.com/churtlabs/FlintTrade/commit/1c7b1a59d4686881479076d9b937133d02ecb739))
* **engine:** read-only lists and model-file checks for the evaluation window ([#592](https://github.com/churtlabs/FlintTrade/issues/592)) ([651ae62](https://github.com/churtlabs/FlintTrade/commit/651ae62a7e508ffcbcc25503bde525921838dc68))
* **engine:** refuse what NSE refuses, and count orders by the strict second ([#694](https://github.com/churtlabs/FlintTrade/issues/694)) ([cfed0b7](https://github.com/churtlabs/FlintTrade/commit/cfed0b7a18e452df96c37d46462e33a647c61e5f))
* **engine:** run Practice orders without Python, and close Live accounts from Rust ([#789](https://github.com/churtlabs/FlintTrade/issues/789)) ([9c867ae](https://github.com/churtlabs/FlintTrade/commit/9c867aeb4a88c56b41c00b0a0ce6718e868f6491))
* **engine:** save strategies with every version and their originals ([#742](https://github.com/churtlabs/FlintTrade/issues/742)) ([071a4dd](https://github.com/churtlabs/FlintTrade/commit/071a4dd7ed555c4bab76ec9041588743bfdc8328))
* **engine:** serve sign-in, the PIN and sessions from Rust, behind a switch ([#683](https://github.com/churtlabs/FlintTrade/issues/683)) ([842c132](https://github.com/churtlabs/FlintTrade/commit/842c1320f5428abd439a926509e02255dd26c1a9))
* **engine:** serve the Rust order routes from the host behind a switch ([#666](https://github.com/churtlabs/FlintTrade/issues/666)) ([c737422](https://github.com/churtlabs/FlintTrade/commit/c73742269eeb3c83c28e6454c745d899751ef105))
* **engine:** settle Practice options and futures after they expire ([#722](https://github.com/churtlabs/FlintTrade/issues/722)) ([0305ab4](https://github.com/churtlabs/FlintTrade/commit/0305ab4b124eaa80161f8ab059cd328053bbb75a))
* **engine:** take intraday entries only in shares Upstox takes intraday ([#708](https://github.com/churtlabs/FlintTrade/issues/708)) ([d6ab26f](https://github.com/churtlabs/FlintTrade/commit/d6ab26f1c3fe3cf0a7753044bbd74e64c36831bf))
* **engine:** take only reducing orders in a stock in the F&O ban ([#697](https://github.com/churtlabs/FlintTrade/issues/697)) ([3b9773c](https://github.com/churtlabs/FlintTrade/commit/3b9773c2b919cb7ad6b9a7e0815f8f50ab8cce62))
* **engine:** the decision model warns on the user's own orders ([#689](https://github.com/churtlabs/FlintTrade/issues/689)) ([e81c01a](https://github.com/churtlabs/FlintTrade/commit/e81c01a7cb63da32a0caaac920541aef48843a4b))
* **engine:** the user can change or switch off every FlintTrade limit on their own orders ([#711](https://github.com/churtlabs/FlintTrade/issues/711)) ([7c07164](https://github.com/churtlabs/FlintTrade/commit/7c0716423b15a7e4280fe49e7575e3301db2096a))
* **engine:** warn about the price range and surveillance of the day ([#788](https://github.com/churtlabs/FlintTrade/issues/788)) ([6f1e479](https://github.com/churtlabs/FlintTrade/commit/6f1e4795760a9eff0f8929855b7dce7f3b5c9db6))
* **engine:** warn before a contract settles in shares, and repair Live brackets and closing ([#799](https://github.com/churtlabs/FlintTrade/issues/799)) ([652af14](https://github.com/churtlabs/FlintTrade/commit/652af14ca5e9b6cb5406f94d15c38503cb17df88))
* guard Live with a clock check, a risk notice and API key limits, and send baskets ([#839](https://github.com/churtlabs/FlintTrade/issues/839)) ([7db6e43](https://github.com/churtlabs/FlintTrade/commit/7db6e4315ecabd595916a6fad515f330150e15d8))
* **historical:** run the history store on the Rust core and store ([#560](https://github.com/churtlabs/FlintTrade/issues/560)) ([28f7c36](https://github.com/churtlabs/FlintTrade/commit/28f7c36c542006dbb845a64dab05a695efc32924))
* **host:** check the decision model's files before an AI order relies on it ([#811](https://github.com/churtlabs/FlintTrade/issues/811)) ([9366a13](https://github.com/churtlabs/FlintTrade/commit/9366a13fb8a7d5bd7b212f256b0c7cd313e4d8c9))
* **host:** check this computer's address against the ones registered with brokers ([#772](https://github.com/churtlabs/FlintTrade/issues/772)) ([f4feee3](https://github.com/churtlabs/FlintTrade/commit/f4feee36e509cd8eba7695f3b4581b4cfdc85131))
* **host:** finish a new install where no Python runs ([#779](https://github.com/churtlabs/FlintTrade/issues/779)) ([124382a](https://github.com/churtlabs/FlintTrade/commit/124382a795b09ea3624f199f4218dcfbb91ea73e))
* **host:** keep what was traded at the brokers in the journal ([#794](https://github.com/churtlabs/FlintTrade/issues/794)) ([5cd99a4](https://github.com/churtlabs/FlintTrade/commit/5cd99a4227f87e649d735ee31440155cb896f1d2))
* **host:** name the falls in a strategy test that were nobody's loss ([#783](https://github.com/churtlabs/FlintTrade/issues/783)) ([c3b6dd3](https://github.com/churtlabs/FlintTrade/commit/c3b6dd303f572f5187d64f78adfab2fc9d517a9b))
* **host:** read contracts, history, holidays and NSE's daily files in Rust ([#756](https://github.com/churtlabs/FlintTrade/issues/756)) ([0934c81](https://github.com/churtlabs/FlintTrade/commit/0934c81bd32edd757988dd65b1ed2045dc58ea1a))
* **host:** record live prices to disk ([#724](https://github.com/churtlabs/FlintTrade/issues/724)) ([120dc69](https://github.com/churtlabs/FlintTrade/commit/120dc69bc539a190481cdd58489169515302d939))
* **host:** remote access gateway with pairing, Tailscale only and Live refused from remote ([#669](https://github.com/churtlabs/FlintTrade/issues/669)) ([37071d7](https://github.com/churtlabs/FlintTrade/commit/37071d7d7c595eaaee7789bc172df735f1464e22))
* **host:** run Practice orders in Rust by default ([#746](https://github.com/churtlabs/FlintTrade/issues/746)) ([392c548](https://github.com/churtlabs/FlintTrade/commit/392c548a5f75632436ac5bac24cdfb0f3b870f45))
* **host:** run the Upstox SDK feed in the engine and stream common prices to the desk ([#612](https://github.com/churtlabs/FlintTrade/issues/612)) ([b692b6f](https://github.com/churtlabs/FlintTrade/commit/b692b6f71d6b3ed3ec55ccd52af5bb2417adabe9))
* **host:** serve port 5100 from a Rust host in front of Flask ([#540](https://github.com/churtlabs/FlintTrade/issues/540)) ([7366311](https://github.com/churtlabs/FlintTrade/commit/73663113b98d203470b9697568e38a8ce89ddd8a))
* **host:** start and stop a saved strategy on the Practice account ([#795](https://github.com/churtlabs/FlintTrade/issues/795)) ([dd4ab47](https://github.com/churtlabs/FlintTrade/commit/dd4ab47c05cc67f0befae79a8a380c05f917e865))
* **host:** test a strategy on past prices and compare its trades ([#774](https://github.com/churtlabs/FlintTrade/issues/774)) ([5255c52](https://github.com/churtlabs/FlintTrade/commit/5255c52915217f05fd8b1ee9c8d9b1940ff45f76))
* **host:** test strategies and models overnight ([#781](https://github.com/churtlabs/FlintTrade/issues/781)) ([c064796](https://github.com/churtlabs/FlintTrade/commit/c064796e52d3d1b58b4e62be6fdc77a27043cf1e))
* **host:** the Rust host owns the workspace and shares its locks with Flask ([#692](https://github.com/churtlabs/FlintTrade/issues/692)) ([d4c6cc4](https://github.com/churtlabs/FlintTrade/commit/d4c6cc4f3736e3cbf191b76c276ba0db7971a967))
* **host:** write Live orders to Upstox in Rust, with Live still locked ([#748](https://github.com/churtlabs/FlintTrade/issues/748)) ([4dbc327](https://github.com/churtlabs/FlintTrade/commit/4dbc3279706113daf3f991a53969ce5a1c14ba6e))
* **host:** write the morning brief's question and keep its answer ([#785](https://github.com/churtlabs/FlintTrade/issues/785)) ([6f2cfbc](https://github.com/churtlabs/FlintTrade/commit/6f2cfbc6bc5c57f105372b5a8402eb473172da40))
* **journal:** run the trade journal on the Rust core and store ([#555](https://github.com/churtlabs/FlintTrade/issues/555)) ([2d7b709](https://github.com/churtlabs/FlintTrade/commit/2d7b70936bbcb905f869f321392aeeb3224dca81))
* **lab:** test strategies and models on the downloaded prices, as known on the day ([#776](https://github.com/churtlabs/FlintTrade/issues/776)) ([30afd8c](https://github.com/churtlabs/FlintTrade/commit/30afd8c296ebc00622579a99cb5d18572ca52ac2))
* limits across Live accounts, and pausing one of them ([#853](https://github.com/churtlabs/FlintTrade/issues/853)) ([a258a01](https://github.com/churtlabs/FlintTrade/commit/a258a01f8d6ddfe23ed885f826e3ae1dab6d82f5))
* market view, news and owners, your own shortcuts, and the vault's key in the system keychain ([#844](https://github.com/churtlabs/FlintTrade/issues/844)) ([9c58136](https://github.com/churtlabs/FlintTrade/commit/9c58136fbf67f496768ca48ab326c86d6545cac2))
* **market:** save what foreign and Indian funds buy and sell each day ([#862](https://github.com/churtlabs/FlintTrade/issues/862)) ([0804cb5](https://github.com/churtlabs/FlintTrade/commit/0804cb56e6d35b61acdc9791751b360441c30666))
* **models:** score the tabular models from ONNX with tract ([#583](https://github.com/churtlabs/FlintTrade/issues/583)) ([63db366](https://github.com/churtlabs/FlintTrade/commit/63db366eeaae9e9401016a44101f31d934afa141))
* **models:** train signal models with Perpetual in Rust and drop LightGBM ([#661](https://github.com/churtlabs/FlintTrade/issues/661)) ([ec70026](https://github.com/churtlabs/FlintTrade/commit/ec700269103166ab4833d20c0074e9ee6779ab12))
* **native:** ship prebuilt Rust wheels in Docker and the desktop app ([#515](https://github.com/churtlabs/FlintTrade/issues/515)) ([6f4f1ca](https://github.com/churtlabs/FlintTrade/commit/6f4f1ca9a987cd494560eb5ea940f94eacf6863b))
* **orders:** server-side stops, targets and trailing exits ([#484](https://github.com/churtlabs/FlintTrade/issues/484)) ([07ba2dd](https://github.com/churtlabs/FlintTrade/commit/07ba2ddee0d47012f15f333b1ef6f5adc1222c49))
* **practice:** close open MIS positions at the configured square-off time ([#626](https://github.com/churtlabs/FlintTrade/issues/626)) ([6a99927](https://github.com/churtlabs/FlintTrade/commit/6a99927265a7c251552c4520c7f8418dde318e8d))
* **practice:** sell first on the broker's margin and close at Upstox's times ([#700](https://github.com/churtlabs/FlintTrade/issues/700)) ([277b0e2](https://github.com/churtlabs/FlintTrade/commit/277b0e215cfaa18cb2d3ce6b00c56801564dbefb))
* **prices:** live prices from Zerodha, TradeSmart and Delta Exchange ([#846](https://github.com/churtlabs/FlintTrade/issues/846)) ([f26ac55](https://github.com/churtlabs/FlintTrade/commit/f26ac5523bc1f2dbc863d05a49e579b26d34acb4))
* **prices:** prices from Dhan, Groww, INDmoney and Kotak Neo, and of expired contracts and crypto ([#849](https://github.com/churtlabs/FlintTrade/issues/849)) ([350dd69](https://github.com/churtlabs/FlintTrade/commit/350dd69e682f74db26ffec00d2d077d99cd6e619))
* **prices:** rank NSE's shares by their live prices ([#784](https://github.com/churtlabs/FlintTrade/issues/784)) ([4ab61b8](https://github.com/churtlabs/FlintTrade/commit/4ab61b89a788b159539b38b8acf3344f133ef980))
* rate decisions, the budget and US figures in the morning brief ([#838](https://github.com/churtlabs/FlintTrade/issues/838)) ([db8498d](https://github.com/churtlabs/FlintTrade/commit/db8498d66b8c85aca7c73223a92b8d89662e37f1))
* roll a Practice future or option to a later expiry as one order ([#855](https://github.com/churtlabs/FlintTrade/issues/855)) ([3f190c4](https://github.com/churtlabs/FlintTrade/commit/3f190c4f87cc6cd0c0e189f5bc621fafb0df0ad9))
* **rust:** golden contract recorder and replayer ([#501](https://github.com/churtlabs/FlintTrade/issues/501)) ([b48e292](https://github.com/churtlabs/FlintTrade/commit/b48e29213676e046901a04b559b86fa51560ce18))
* **rust:** keep the kill switch's latch and audit in the shared journal and chain ([#688](https://github.com/churtlabs/FlintTrade/issues/688)) ([0e532bc](https://github.com/churtlabs/FlintTrade/commit/0e532bcae19976e1ceea5fcfc86ca1b980437ebd))
* **safety:** keep your order limits behind the PIN and stop a losing day ([#702](https://github.com/churtlabs/FlintTrade/issues/702)) ([b384288](https://github.com/churtlabs/FlintTrade/commit/b3842880937ca39a68d910b39d205fde55684a44))
* **safety:** one kill switch with two buttons ([#704](https://github.com/churtlabs/FlintTrade/issues/704)) ([a586f03](https://github.com/churtlabs/FlintTrade/commit/a586f0388067a1fc71539b6ca671395a56022d9d))
* **safety:** switch the overtrading guard on for Live and Practice entries ([#639](https://github.com/churtlabs/FlintTrade/issues/639)) ([dbeea9f](https://github.com/churtlabs/FlintTrade/commit/dbeea9fca7e0c37dbe0405e9e2020e9c535986e5))
* **safety:** the missing router, emergency, overtrading and Practice square-off rules in Rust ([#654](https://github.com/churtlabs/FlintTrade/issues/654)) ([56375f8](https://github.com/churtlabs/FlintTrade/commit/56375f8b891b96cb0f4b03fc2cb426c62ac8747f))
* **sandbox:** run a Python strategy with no files, network or keys ([#745](https://github.com/churtlabs/FlintTrade/issues/745)) ([26c8927](https://github.com/churtlabs/FlintTrade/commit/26c8927451bb03e4a5fbdf092598f6393eb98424))
* schedules, scan alerts and the day's report without Python ([#848](https://github.com/churtlabs/FlintTrade/issues/848)) ([478b493](https://github.com/churtlabs/FlintTrade/commit/478b49311bd1fc987826f908957b97c55c84aa62))
* **screener:** run scan conditions on the Rust core ([#562](https://github.com/churtlabs/FlintTrade/issues/562)) ([1f7f879](https://github.com/churtlabs/FlintTrade/commit/1f7f879aeb1a8afbfb943d8767cfde6b08a39961))
* **script:** test an OpenAlgo Python script unchanged on past candles ([#752](https://github.com/churtlabs/FlintTrade/issues/752)) ([96f31be](https://github.com/churtlabs/FlintTrade/commit/96f31be431bdd5657394fce21906103b98324113))
* seasonality, volatility, pairs and sector rotation on the desk ([#827](https://github.com/churtlabs/FlintTrade/issues/827)) ([c0f0f0c](https://github.com/churtlabs/FlintTrade/commit/c0f0f0cfeac04272fed417732ecd97bb92051fcd))
* **store:** add flinttrade-store with the workspace lease, SQLite open and snapshots ([#535](https://github.com/churtlabs/FlintTrade/issues/535)) ([9018819](https://github.com/churtlabs/FlintTrade/commit/90188198435dacbe8d1476114f9722e34ecd056c))
* **store:** add, sign in and remove broker accounts through the shared account ledger ([#691](https://github.com/churtlabs/FlintTrade/issues/691)) ([ffbeff6](https://github.com/churtlabs/FlintTrade/commit/ffbeff6c26d306825e5fba836b221c2c04826be2))
* **store:** keep a past day's lot sizes and when each delivery figure was known ([#775](https://github.com/churtlabs/FlintTrade/issues/775)) ([fe80913](https://github.com/churtlabs/FlintTrade/commit/fe80913121a7b70fe5c9157aca89e0e53ddbaf8e))
* **store:** one encrypted backup file, which also moves FlintTrade to a new computer ([#723](https://github.com/churtlabs/FlintTrade/issues/723)) ([cd61441](https://github.com/churtlabs/FlintTrade/commit/cd614418b49ad70b59246d2a5345bef40875a20c))
* **store:** open and migrate the credential vault in Rust ([#537](https://github.com/churtlabs/FlintTrade/issues/537)) ([818499f](https://github.com/churtlabs/FlintTrade/commit/818499fea7b88c3de7d8edb89aad3a01e45632ad))
* **store:** open, check and rebuild every workspace database ([#538](https://github.com/churtlabs/FlintTrade/issues/538)) ([d1ad314](https://github.com/churtlabs/FlintTrade/commit/d1ad314f651fc97ff33be90da18de49035841783))
* **store:** open, check and rebuild the DuckDB files; Parquet export and import ([#539](https://github.com/churtlabs/FlintTrade/issues/539)) ([c4b830b](https://github.com/churtlabs/FlintTrade/commit/c4b830b8acca270859c0cb7439e47d06af1c9e95))
* **strategy-import:** convert more real Pine scripts, with their own loss limits ([#778](https://github.com/churtlabs/FlintTrade/issues/778)) ([7b4cd6c](https://github.com/churtlabs/FlintTrade/commit/7b4cd6c71ac9f9c759c41905d237fb15f1a653a2))
* **strategy-import:** prepare and check AI drafts for platforms with no reader ([#766](https://github.com/churtlabs/FlintTrade/issues/766)) ([687d9fd](https://github.com/churtlabs/FlintTrade/commit/687d9fdba341bf92421a6dbc47e4b3de77bbf0ec))
* **strategy:** add the strategy file, its code view and the runner ([#717](https://github.com/churtlabs/FlintTrade/issues/717)) ([8eb261a](https://github.com/churtlabs/FlintTrade/commit/8eb261a6033063d9f276c19eb03a48706ac2fcac))
* **strategy:** import OpenAlgo Flow workflows ([#732](https://github.com/churtlabs/FlintTrade/issues/732)) ([d1cef54](https://github.com/churtlabs/FlintTrade/commit/d1cef543932ee33df628082cd9212bfd3d1cbb64))
* **strategy:** import Pine Script strategies and compare their trades ([#726](https://github.com/churtlabs/FlintTrade/issues/726)) ([5bceb5a](https://github.com/churtlabs/FlintTrade/commit/5bceb5ac8c5d33ed82093ecf7d8ff42e12bd2aaf))
* **strategy:** import Python, AmiBroker and Chartink strategies ([#736](https://github.com/churtlabs/FlintTrade/issues/736)) ([cb70643](https://github.com/churtlabs/FlintTrade/commit/cb70643ef64294a38e5d7d6b4bc4ff7bdaf120b3))
* **strategy:** lists, Pine arrays and own types, AmiBroker loops and waiting prices ([#845](https://github.com/churtlabs/FlintTrade/issues/845)) ([88da4b5](https://github.com/churtlabs/FlintTrade/commit/88da4b5b4a51131847ecd9468cdf7dcbb503a524))
* **strategy:** read other instruments, pick options by strike, and test fuller Python scripts ([#857](https://github.com/churtlabs/FlintTrade/issues/857)) ([aa86325](https://github.com/churtlabs/FlintTrade/commit/aa86325065106c9937c77831810b236633fea19b))
* **strategy:** read the last swing high and low in a strategy ([#860](https://github.com/churtlabs/FlintTrade/issues/860)) ([80342e0](https://github.com/churtlabs/FlintTrade/commit/80342e029bf7c5b6ac5ac6b4c4d64b7ef08b2010))
* **studio:** add flinttrade-studio for the managed Unsloth Studio engine ([#579](https://github.com/churtlabs/FlintTrade/issues/579)) ([c85956e](https://github.com/churtlabs/FlintTrade/commit/c85956e6b984a716f01e57d32ac5edc1da437197))
* **studio:** connect to Unsloth Studio by address and API key ([#608](https://github.com/churtlabs/FlintTrade/issues/608)) ([f9cf6e7](https://github.com/churtlabs/FlintTrade/commit/f9cf6e71f1819cef82cd6a60374a833baaf159fe))
* **studio:** hash-check the managed Studio install against FlintTrade's own lock ([#594](https://github.com/churtlabs/FlintTrade/issues/594)) ([e5628aa](https://github.com/churtlabs/FlintTrade/commit/e5628aae742e5c5214eeab899721147a2ad13e1e))
* **studio:** install the pinned Studio on Windows x86-64 ([#601](https://github.com/churtlabs/FlintTrade/issues/601)) ([f6facd0](https://github.com/churtlabs/FlintTrade/commit/f6facd0e76fab90fd5f94d90411c1cf307a3ba5c))
* **studio:** sign in to the installed Studio with its desktop secret and mint FlintTrade's keys ([#580](https://github.com/churtlabs/FlintTrade/issues/580)) ([b087eaf](https://github.com/churtlabs/FlintTrade/commit/b087eaf81e2c1efd738d22b51990c030f0484002))
* **studio:** the decision model through Unsloth's Decision API, and Studio client fixes ([#656](https://github.com/churtlabs/FlintTrade/issues/656)) ([badc50e](https://github.com/churtlabs/FlintTrade/commit/badc50ec8bca92634c56fa3fc15ae6766b369c7a))
* **studio:** the rest of Unsloth Studio's API, so every route is covered ([#668](https://github.com/churtlabs/FlintTrade/issues/668)) ([5bdcf8b](https://github.com/churtlabs/FlintTrade/commit/5bdcf8bf74071435bc23bb3dc9853640088e2b5e))
* **studio:** Unsloth connection, keys, version, system and the full route list ([#658](https://github.com/churtlabs/FlintTrade/issues/658)) ([a5beb0e](https://github.com/churtlabs/FlintTrade/commit/a5beb0e5aa75f336f02c86dcace34d63b2337fc9))
* **studio:** Unsloth data and RAG ([#665](https://github.com/churtlabs/FlintTrade/issues/665)) ([bfaf7ca](https://github.com/churtlabs/FlintTrade/commit/bfaf7caa16b588816ed9a653d2414a8671eda8ba))
* **studio:** Unsloth media ([#667](https://github.com/churtlabs/FlintTrade/issues/667)) ([3eb008b](https://github.com/churtlabs/FlintTrade/commit/3eb008b8a1c87945a189e671f194bede6543bf2c))
* **studio:** Unsloth models and chat ([#662](https://github.com/churtlabs/FlintTrade/issues/662)) ([65f1092](https://github.com/churtlabs/FlintTrade/commit/65f109221bdcd0750d8b6a4563416ee1066e4a2d))
* **studio:** Unsloth training and export ([#663](https://github.com/churtlabs/FlintTrade/issues/663)) ([f047c01](https://github.com/churtlabs/FlintTrade/commit/f047c011a9c182eef75574c6e1ec82f31ede0dfa))
* **terminal:** one design token set ([#488](https://github.com/churtlabs/FlintTrade/issues/488)) ([373422c](https://github.com/churtlabs/FlintTrade/commit/373422caf2622490cc4d858adf95a7c98673a749))
* **terminal:** single shell bar with layout tabs ([#489](https://github.com/churtlabs/FlintTrade/issues/489)) ([9a40f9c](https://github.com/churtlabs/FlintTrade/commit/9a40f9cb11633aff836b73d5d0f155ec38033cbb))
* **update:** bring newer order rules and charges without a new version ([#780](https://github.com/churtlabs/FlintTrade/issues/780)) ([e9fea22](https://github.com/churtlabs/FlintTrade/commit/e9fea221aee5f70c8f8f29507d2cfa9b95ed49ff))
* **update:** updates, going back a version, and first setup without Python ([#767](https://github.com/churtlabs/FlintTrade/issues/767)) ([3f8c29f](https://github.com/churtlabs/FlintTrade/commit/3f8c29f77af81f5e569cd5cfdde20d3262caeb49))
* **view:** shared words, en-IN formatter and view models for the desk and web client ([#544](https://github.com/churtlabs/FlintTrade/issues/544)) ([72e5186](https://github.com/churtlabs/FlintTrade/commit/72e518638268701377fb57ba017296b80e4019c9))
* **view:** the desk's five themes, text sizes and link colours as data ([#546](https://github.com/churtlabs/FlintTrade/issues/546)) ([31bafc3](https://github.com/churtlabs/FlintTrade/commit/31bafc3d9eb032f82a1f9696cb292b36e1ea415e))


### Fixed

* **agent:** say plainly why a strategy did not pass overnight ([#809](https://github.com/churtlabs/FlintTrade/issues/809)) ([dc14bfa](https://github.com/churtlabs/FlintTrade/commit/dc14bfa2f6877782ca985eafd5b32e30c2454119))
* **ai:** train signal models on arrays for LightGBM 4.7 ([#584](https://github.com/churtlabs/FlintTrade/issues/584)) ([53c2a98](https://github.com/churtlabs/FlintTrade/commit/53c2a98bfbfc0458676836a9be1c0e5afc566d28))
* **charges:** charge commodity options tax at 0.05% of the premium ([#699](https://github.com/churtlabs/FlintTrade/issues/699)) ([fbf6399](https://github.com/churtlabs/FlintTrade/commit/fbf6399294f5a77375cc6fa4add9bc02b218f72c))
* chart Live refusal and Practice limit exits ([#495](https://github.com/churtlabs/FlintTrade/issues/495)) ([ee8292c](https://github.com/churtlabs/FlintTrade/commit/ee8292c87e207018eec8d45d4efef1eb1650cac5))
* **ci:** checkout base branch tip in cla-gpg-binding ([#609](https://github.com/churtlabs/FlintTrade/issues/609)) ([02dba46](https://github.com/churtlabs/FlintTrade/commit/02dba46e833047c0e9ddfe953350a3ec3861cad8))
* **ci:** keep the existing desktop release channel when publishing ([#457](https://github.com/churtlabs/FlintTrade/issues/457)) ([cace4cb](https://github.com/churtlabs/FlintTrade/commit/cace4cbc9c837d1e7e0a5aa24cf856a36d4d48dd))
* **ci:** let Release Please refresh the lock on an empty uv cache ([#681](https://github.com/churtlabs/FlintTrade/issues/681)) ([b41a0da](https://github.com/churtlabs/FlintTrade/commit/b41a0dab720824ee81f4b235d65aeb7e6ec1984a))
* **core:** add BSE's exchange charges from 1 January 2027 ([#698](https://github.com/churtlabs/FlintTrade/issues/698)) ([14f0e23](https://github.com/churtlabs/FlintTrade/commit/14f0e231af200ae332d27676cf656d6a3506c1f9))
* **core:** bring order rules up to date and add each broker's charges ([#719](https://github.com/churtlabs/FlintTrade/issues/719)) ([0de97ca](https://github.com/churtlabs/FlintTrade/commit/0de97ca038b4c9916ebbd828714bed7b5dca9c8e))
* **core:** charge exchange-traded funds their own transaction tax ([#735](https://github.com/churtlabs/FlintTrade/issues/735)) ([8837f79](https://github.com/churtlabs/FlintTrade/commit/8837f791b17f88c1caa8191281b5ddd733ac8f95))
* **core:** name the churtlabs organisation as the repository owner ([#696](https://github.com/churtlabs/FlintTrade/issues/696)) ([bde0aea](https://github.com/churtlabs/FlintTrade/commit/bde0aeae28c68677acf98dd32bc1788d0444c67f))
* **data:** make QuestDB read-only by default ([#442](https://github.com/churtlabs/FlintTrade/issues/442)) ([3c5379a](https://github.com/churtlabs/FlintTrade/commit/3c5379a48194880f358031cf3d52370771ab775d))
* **deps:** clear the plist and lightgbm advisories blocking every PR ([#647](https://github.com/churtlabs/FlintTrade/issues/647)) ([14b75ee](https://github.com/churtlabs/FlintTrade/commit/14b75ee9e9fb79a8e9489dfbf0889c74e8c02bef))
* **deps:** clear the probe-image-size and Pillow advisories blocking every PR ([#650](https://github.com/churtlabs/FlintTrade/issues/650)) ([7526614](https://github.com/churtlabs/FlintTrade/commit/7526614a93f2622f8dd9da14d29242d937f44af0))
* **deps:** patch cross-spawn, tar and ws audit advisories ([#478](https://github.com/churtlabs/FlintTrade/issues/478)) ([f65742a](https://github.com/churtlabs/FlintTrade/commit/f65742af3743aa24d56e223b3256864c30bda2ab))
* **deps:** patch the security warnings the Rust build still carries ([#730](https://github.com/churtlabs/FlintTrade/issues/730)) ([9ff1a92](https://github.com/churtlabs/FlintTrade/commit/9ff1a92b7434438b3d89719da349fe7b2c3783d2))
* **desk:** choose Practice without the desk closing ([#693](https://github.com/churtlabs/FlintTrade/issues/693)) ([70fdd5d](https://github.com/churtlabs/FlintTrade/commit/70fdd5d51593d82ca4a6eab676deebdac65129c6))
* **desk:** don't lock while the pointer is in use, and time prices every night ([#859](https://github.com/churtlabs/FlintTrade/issues/859)) ([8668eb1](https://github.com/churtlabs/FlintTrade/commit/8668eb1d1df1a273ed9e9446526a5aee23a16dd0))
* **desk:** hear every press on the ticket and keep a typed limit ([#830](https://github.com/churtlabs/FlintTrade/issues/830)) ([bfdf5cb](https://github.com/churtlabs/FlintTrade/commit/bfdf5cb3d2c715c3bfad1062c27e7978ecd47c51))
* **desk:** zbus and zvariant without RUSTSEC-2026-0740 and 0741 ([#762](https://github.com/churtlabs/FlintTrade/issues/762)) ([125bbb6](https://github.com/churtlabs/FlintTrade/commit/125bbb66fd1d1fa74babe2fdc1ddf7432a3ce8eb))
* **engine:** let a person always cancel and close, and remember every unclear Live order ([#757](https://github.com/churtlabs/FlintTrade/issues/757)) ([96ee05c](https://github.com/churtlabs/FlintTrade/commit/96ee05cc6acf0d00e8705b8f9d90e66845c78aa6))
* **engine:** restore the decision model's order size limit and send order notes ([#682](https://github.com/churtlabs/FlintTrade/issues/682)) ([ceb0a49](https://github.com/churtlabs/FlintTrade/commit/ceb0a495ede0f0b2cf8a3fd29cd23e476ec5f63f))
* **feed:** keep live prices as the broker sent them ([#714](https://github.com/churtlabs/FlintTrade/issues/714)) ([0b68a10](https://github.com/churtlabs/FlintTrade/commit/0b68a10cd1e7b00a73be98d36e8654b303293db3))
* **gateway:** cap the order rate at 10 per second per exchange ([#439](https://github.com/churtlabs/FlintTrade/issues/439)) ([efb1bc1](https://github.com/churtlabs/FlintTrade/commit/efb1bc129c09a290f5ed6e284635f60da6e4685c))
* **golden:** compare market timings the same on any day ([#525](https://github.com/churtlabs/FlintTrade/issues/525)) ([4ed761d](https://github.com/churtlabs/FlintTrade/commit/4ed761db550bed9cc03591564f651c247ca28caa))
* **golden:** wait the full allowance for WebSocket replies on replay ([#524](https://github.com/churtlabs/FlintTrade/issues/524)) ([68c0375](https://github.com/churtlabs/FlintTrade/commit/68c037521959cefe4b1d2eae065341ce96240941))
* **host:** keep contract names and charges in the journal after a restart ([#803](https://github.com/churtlabs/FlintTrade/issues/803)) ([34cd3cb](https://github.com/churtlabs/FlintTrade/commit/34cd3cb55c8372c55e7717cbf2878fdd17770e7a))
* **host:** keep the Mac's saved broker keys readable after an update ([#864](https://github.com/churtlabs/FlintTrade/issues/864)) ([cc561a4](https://github.com/churtlabs/FlintTrade/commit/cc561a4e6b0d551c5fc4d212b0f85e8828fb4d20))
* **host:** read Upstox's real holiday list and contract files ([#738](https://github.com/churtlabs/FlintTrade/issues/738)) ([2430fbf](https://github.com/churtlabs/FlintTrade/commit/2430fbf1f6c058de129d97dd669bbe00a2d9a0d0))
* **host:** warn before a strategy starts, and name fills nobody could have had ([#810](https://github.com/churtlabs/FlintTrade/issues/810)) ([2533dc0](https://github.com/churtlabs/FlintTrade/commit/2533dc0f30b0cda575b60f0bb4335bce8725c474))
* keep a sign-in in the hour before 08:00 IST until the next morning ([#465](https://github.com/churtlabs/FlintTrade/issues/465)) ([ad73471](https://github.com/churtlabs/FlintTrade/commit/ad73471898b01a2b62eaa1304239d5ad152173bb))
* **orders:** apply broker and exchange rules on the ticket and acknowledge Live once ([#458](https://github.com/churtlabs/FlintTrade/issues/458)) ([45d1de0](https://github.com/churtlabs/FlintTrade/commit/45d1de0170bd143a34ba0d544949595e49eaa392))
* **orders:** keep a lost submit locked and reserve space for the unknown outcome ([#459](https://github.com/churtlabs/FlintTrade/issues/459)) ([5abb999](https://github.com/churtlabs/FlintTrade/commit/5abb999578856e26bb14b38b1c77de540a884a78))
* **orders:** send Cancel All once and give every disabled action a reason ([#466](https://github.com/churtlabs/FlintTrade/issues/466)) ([5a9fdaa](https://github.com/churtlabs/FlintTrade/commit/5a9fdaa7102e712946ce0f43fd8da23fa5d160a6))
* **orders:** update index freeze limits to NSE/FAOP/77683 ([#482](https://github.com/churtlabs/FlintTrade/issues/482)) ([421a62e](https://github.com/churtlabs/FlintTrade/commit/421a62e5bba6cc79f1315825f8bd9e5259cfcb48))
* remove copy that promises unavailable features ([#468](https://github.com/churtlabs/FlintTrade/issues/468)) ([c8c6f53](https://github.com/churtlabs/FlintTrade/commit/c8c6f5311d47eebc72c8773f655a671e53cc52fd))
* **safety:** repair Practice orders, the Journal and the Live loss exit ([#707](https://github.com/churtlabs/FlintTrade/issues/707)) ([b964d40](https://github.com/churtlabs/FlintTrade/commit/b964d40b8315532e8300882ff54d27ac604a31c6))
* **store:** restore backups on Windows, and test the app there every week ([#749](https://github.com/churtlabs/FlintTrade/issues/749)) ([a7158b1](https://github.com/churtlabs/FlintTrade/commit/a7158b1ad1c32d400ee45dd72d4cf49847e089fa))
* **update:** don't offer the version the user just went back from as a 0 MB download ([#782](https://github.com/churtlabs/FlintTrade/issues/782)) ([dd73c43](https://github.com/churtlabs/FlintTrade/commit/dd73c437e658b2f7561a738788cdf07b80e3eb41))


### Changed

* **ai:** retire the AI Centre's dropped providers and agent backends into Studio ([#591](https://github.com/churtlabs/FlintTrade/issues/591)) ([7b3fb9a](https://github.com/churtlabs/FlintTrade/commit/7b3fb9a8d0bbf557bc009d2416864b9bdc5b03e3))
* **backtest:** move the tick engine into the Cargo workspace as flinttrade-backtest ([#521](https://github.com/churtlabs/FlintTrade/issues/521)) ([68ae952](https://github.com/churtlabs/FlintTrade/commit/68ae95238ccd3cf7855b88b16aad2108669f1307))
* **backtest:** tick engine uses flinttrade-core sessions, option maths and EMA ([#565](https://github.com/churtlabs/FlintTrade/issues/565)) ([2bc6f44](https://github.com/churtlabs/FlintTrade/commit/2bc6f4476190f0fe49d0ac1fe5cf6d64b8d93f3b))
* **ci:** make the slow test jobs faster ([#706](https://github.com/churtlabs/FlintTrade/issues/706)) ([cec2ca9](https://github.com/churtlabs/FlintTrade/commit/cec2ca9865298994037042d595535cf80e0e3e34))
* **core:** point the Phase 1 Python callers at flinttrade-core and delete the Python copies ([#526](https://github.com/churtlabs/FlintTrade/issues/526)) ([268389a](https://github.com/churtlabs/FlintTrade/commit/268389a27fafd61663ba82d7717538839c3648f6))
* **desk:** drop Demo mode; Practice and Live only, both behind a broker ([#611](https://github.com/churtlabs/FlintTrade/issues/611)) ([d48293d](https://github.com/churtlabs/FlintTrade/commit/d48293da538b618b94666be980d513a633c16b37))
* **desk:** move the desk's UI-free code into flinttrade-desk-core ([#619](https://github.com/churtlabs/FlintTrade/issues/619)) ([f87b820](https://github.com/churtlabs/FlintTrade/commit/f87b8204fadbc6d8f1f92bae9b058e9419ca48bc))
* **view:** read wire money as exact decimals on arrival ([#604](https://github.com/churtlabs/FlintTrade/issues/604)) ([49098ce](https://github.com/churtlabs/FlintTrade/commit/49098ceec47fb2162e6f82a9ceba0b487b79c749))

## [Unreleased]

### Changed

- **Practice orders run in Rust.** On Linux and macOS the Rust app now places, fills and settles Practice orders, with live prices from a signed-in Upstox account. Limit and stop orders fill when the price reaches them, and a resting order with no live price to fill it is refused instead of left waiting. Options and futures settle after they expire, also after a restart with no screen open. Live orders stay locked. Practice prices from Kotak Neo's server feed work only on the Python order routes: set `FLINTTRADE_RUST_ORDER_ROUTES=false` to go back to them. Windows still uses the Python ones.

- **The Practice agent keeps to the AI order limit.** Its new orders carry at most the lots saved as the AI limit, one unless you changed it. It can still close a position of any size in one order.

- **Index freeze limits per NSE/FAOP/77683.** BANKNIFTY is 600 (was 900) and FINNIFTY is 1,200 (was 1,800). NIFTY 1,800, MIDCPNIFTY 2,800, NIFTYNXT50 600 and NIFTYFPI 8,500 are unchanged. An order above the limit is refused, and the Order Pad label reads "Max 600 per order" for BANKNIFTY.
- **Sign-in in the hour before 08:00 IST.** Sessions still end at 08:00 IST. Signing in during the hour before that boundary lasts until 08:00 IST the following day. A grant that would outlast the current session is refused with HTTP 409 and "Not started. Session ends at 08:00 IST. Sign in again to continue." The grant is not created. PIN unlock, a Live switch, a Mode downgrade, and a Setup resume keep that expiry and return it as `expires_at`. Setup create uses the same sign-in rule and also returns `expires_at`.

- **QuestDB writes are off by default.** The QuestDB client, ILP bridge, and tick-ingest route do not create tables or insert data unless `QUESTDB_WRITE_ENABLED=true`, or the client is constructed with `allow_writes=True`. Reads keep working. A refused write raises `QuestDBWritesDisabledError`, and the ingest route returns HTTP 403. `POST /api/v1/data/questdb/query` runs only recognised read-only SQL while writes are off; any other statement returns HTTP 403 with `QuestDB writes are disabled. Enable writes by setting QUESTDB_WRITE_ENABLED=true or by passing allow_writes=True.` Optional `QUESTDB_HOST`, `QUESTDB_HTTP_PORT`, `QUESTDB_ILP_PORT`, and `QUESTDB_PG_PORT` settings select the instance.

- **Decision model naming.** The order-admission check is called the decision model on screen and in the API. Laya remains the name of the model it runs, `convaiinnovations/laya`, pinned through `laya[serve]`. The Status row, Settings, start controls, and refusals say Decision model. `POST /api/v1/laya/start` is now `POST /api/v1/decision-model/start`, and `/api/v1/laya/qualification` with its `/configuration` route is now `/api/v1/decision-model/qualification`. `GET /api/v1/ping` reports `decision_model` and `decision_model_*` fields, and `GET /api/v1/operator/status` reports the check under `decision_model`. Place refusals use the codes `decision_model_denied`, `decision_model_clamp`, and `decision_model_unverified`. The incident class is `decision_model`. Settings read from the environment use the `FLINTTRADE_DECISION_MODEL_` prefix, for example `FLINTTRADE_DECISION_MODEL_PORT`. The old names are not read.

- **Order rules before an order is sent.** One dated table of exchange, broker, and product rules is checked by the order ticket, the Scalper preset, the option chain, the server order routes, Practice, and backtests. A blocking rule disables Place and shows its message on the ticket's reserved line; the server refuses the same order (HTTP 400 `order_rule_blocked`, or 429 when a broker order-rate window is full). A warning keeps Place enabled. A price the user entered is never changed. The table is published at `docs/BROKER_AND_EXCHANGE_RULES.md` and generated by `scripts/order_rules_table.py`.

- **No market or stop-market orders on options.** Option orders from the ticket, the option chain, the basket builder, and the Scalper open as limit or stop-limit orders. A plain market or stop-market option order is refused on the ticket, the order API, and in Practice. Backtests convert option market and stop-market orders to limit and stop-limit within 3% of the last price. A Practice market order fills at once at the last price, and the ticket notes the 3% cap.

- **BSE stop-loss gap and price bands.** A BSE option stop-loss whose limit is too far from its trigger is refused with "Stop-loss limit must be within ₹X of trigger." A price that may be outside the exchange band shows a warning.

- **Stop-loss triggered · not filled.** Positions and Orders show this status when a stop-loss triggered without filling. Exit now opens a limit ticket for the full open quantity at the bid to sell or the ask to buy, else the last price; nothing is sent until the user places it.

- **Turn on Live.** The first switch to Live asks once for acknowledgement that orders are sent from this computer through the user's broker account. It is asked again only when the text changes. Practice never asks.

- **Broker wording.** Order messages name the selected broker. A stop-loss and target are placed as separate orders, and the ticket says so. Practice does not place them.

- **Option square-off and exit-all.** An option exit goes out as a reduce-only limit at the cap price, taken from the position's last price. The confirm line shows that price. If a position has no last price, Exit now opens a limit ticket for that position only.

- **AI Centre tab renamed to Analysis.** The AI Centre tab and panel title that read Signals now read Analysis, and the panel no longer repeats a "Trading Signals" heading. The signal list and the signals API are unchanged.

- **Mode, broker, and decision-model docs.** The Mode chip is taken from the JWT session claim (`explore`, `practice`, or `live`) and shows **Example**, **Practice**, **Live**, or **Unavailable**. An unconfirmed claim shows Unavailable, never Example. Connected (read) is a broker status, not a Mode and not a menu item. Choosing Practice as Guest opens Setup and does not call `POST /v1/auth/mode`. The Status row is labelled Decision model. Its value can be Downloading. `GET /api/v1/operator/status` reports that check under `decision_model`. The market chip reads Transition only from 7 December 2026. Practice is no longer described as paper trading. Bug reports and the security policy list Practice and Live as Modes. The product modes page is published at `/docs/product-modes`, and `/product-modes` opens that same page.

- **Entry admission and the runner session are separate answers.** `accepts_new_entries` is true only when a new risk-increasing order would be admitted, and it matches order admission and market timings. `session_active` stays true through the runner's exit window, including MCX until 23:55 and NCDEX at the 17:00 gate. The practice strategy tick and the autonomous trader keep running through the exit window. A new risk-increasing order needs both the runner session and admission. An exit or square-off needs only the runner session, so cash auction entry does not open a new order after 15:30. Square-off times, NCDEX standard hours, and the timings payload are unchanged. The old scheduler open check remains as a deprecated alias of the runner session.

- **One session answer.** Order admission, the scheduler, the strategy runner, and market timings read one session decision. Timings publish that live decision, including weekends, exchange holidays, and special sessions. A closed day does not advertise the ordinary close. NCDEX timings use the 17:00 gate close. MCX timings use the 23:30 gate close on an ordinary day, and the Muhurat window on that session. The MCX runner still treats 23:55 as the session end. Cash phase helpers take the session date. The Order Pad session badge follows the dated cash phase, or the selected exchange.

- **NSE session clock from 7 December 2026.** Cash continuous trading runs until 15:30. The closing auction is 15:30–15:40. Order matching is 15:40–15:45, then a transition until 15:50, and the post-close session stays 15:50–16:00. Cash auction order entry stops from 15:38, when that entry can already have closed at random. Equity derivatives are not in the auction. NSE and BSE equity derivatives run until 15:45. An index contract stops at 15:30 on the expiry written on its symbol. A supplied expiry calendar confirms that date. A new order stays closed when the expiry cannot be read, or when a supplied calendar does not list it. Stock derivatives stay open until 15:45, including on expiry day. Order admission, including a live order and a modify, reads the expiry on the contract symbol and confirms it with the expiry calendar when one is supplied. A new order is refused after that expiry date, and on a Saturday, Sunday, or exchange holiday. A reduce-only exit is not blocked by a missing calendar on a day that symbol is not expiring, and it stays closed when the exchange itself is closed. NSE and BSE index names, including BANKEX, use the index close. The safety check uses the Muhurat session hours and stays closed outside them. The scheduler and the timings API use this same close. Dates before 7 December 2026 keep the current clock, and the Muhurat session still overrides it. Follows SEBI circular HO/47/11/11(3)2025-MRD-POD2/I/23843/2026 (15 October 2026), sections 4.2.4 and 4.2.5, and NSE circulars NSE/CMTR/77355 and NSE/FAOP/77356 (6 November 2026).

- **Electron 45.7.0 desktop shell.** The shell bundles Node 24.23.0. The supported Node floor is `>=22.23.4`; the development target remains Node 24.

- **Unified application shell.** The app bar lists Terminal, Testing,
  Portfolio, Automation, Reports, Learn, Brokers, Settings, and System.
  Older addresses open the matching app and keep the query string, hash,
  and navigation state: `/home` and `/trade` open Terminal, `/invest`
  opens Portfolio, `/lab` opens Testing, `/automate` and `/ai` open
  Automation, `/ditto` opens Brokers, `/admin` opens System, and `/login`
  opens `/welcome`. The public site permanently redirects `/explore`
  (HTTP 308) to the Demo at `/demo-app/welcome`.
  The public demo bundle replaces `/explore` with Terminal. An installed
  build replaces `/explore` with `/welcome`; a signed-in Welcome then
  continues through `/trade` to Terminal. A signed-out installed visit
  stays on `/welcome`.

- **Execution sessions, protection grants, diagnostics, incidents,
  datasets, and knowledge.** Loopback session routes now cover
  `/api/v1/execution-sessions` (a Testing run keeps the Practice account
  for that run), `/api/v1/protection/grants`,
  `GET /api/v1/system/diagnostics`, `/api/v1/system/incidents`,
  `GET /api/v1/data/datasets`, and `/v1/knowledge` with `/v1/learning`.

- **Mode header check.** When `X-FlintTrade-Mode` is present and differs
  from the JWT `mode` claim, order routes return HTTP 403
  `{"status":"error","message":"X-FlintTrade-Mode does not match the authenticated mode"}`
  with no `code` field.

- **Quantity admission.** Before Laya, a lot multiple or a freeze breach
  is HTTP 400 `quantity_admission`. The Order Pad shows the lot sentence
  once, inline: `Quantity must be a multiple of the lot size (N).` An
  unverified lot is `Not placed. The lot size for <name> isn't verified.`
  An order over the per-order freeze limit is refused with HTTP 400 and
  code `quantity_admission`. The message gives the limit, names the
  instrument, and asks for smaller orders. The order is not split. The
  figures are the contract's lot and the broker or exchange freeze limit,
  not published constants. The Practice sandbox returns an unverified lot as HTTP 400
  with that message and no `code` field.

- **Exit-all fails closed.** Unavailable position evidence is HTTP 503
  `Position evidence unavailable; no square-off was sent.` Ambiguous
  evidence is HTTP 409 `Position evidence is ambiguous; no square-off was sent.`
  When broker orders cannot be read, a further exit is HTTP 409
  `exit_orders_unreadable`: `Not placed. Broker orders for SYMBOL are unavailable. Reconcile them before another exit.`

- **TOTP install key.** The `FLINTTRADE_TOTP_KEY` environment override is removed. The authenticator secret is encrypted with the install key (`totp_install_key`) only, and a set variable is ignored.

### Added

- **Operator status.** `GET /api/v1/operator/status` is an authenticated read of the session mode, whether Live is unlocked, whether a broker is Connected (read), the decision model, the kill switch, the session, broker account status, dispatch counts, strategy rows, and whether startup is paused. Connected (read) is a broker status, not a mode. Each part is taken from the check that already owns it. A part that cannot be read is unknown, with a fixed reason, and the rest of the document is still returned. The route does not place an order, latch the kill switch, start or stop a strategy, or refresh a broker token.

- **Mode honesty bar.** One line under the TopBar for Example, and for
  Practice and Live. Widgets also identify illustrative and fallback figures
  with Sample/Example source labels. An incident, when one is showing, sits
  above the mode line and does not replace it.

- **Service connections and in-process `BrokerReadPort`.** The backend now
  ships a rights-aware service-provider catalogue, static LLM/data profiles,
  and an inert persisted service-connection control plane. Listing or saving a
  connection does not resolve, probe, authenticate to, or start that provider.
  Exact broker reads in this change are the in-process `BrokerReadPort`
  contract (quotes, depth, history, balances, books, and related methods) —
  not a restored terminal Brokers screen or a new public HTTP read family.

- **Native broker account transaction foundation.** Strict mutation contracts,
  encrypted durable claims, witnessed workspace recovery and retained worker
  custody underpin the synthetic account coordinator. Read generations verify
  durable enrolment and workspace coherence. Terminal receipts retain redacted
  audit events with stable identities and verified retryable delivery. Native
  account HTTP mutations remain `503` and native reads remain `409` until their
  separate production cutovers. Refs #328.

- **Estimated charges on Practice fills.** Every Practice fill runs through the shared Indian statutory calculator and stores the breakdown and the day's charges total. Fills show `Charges ₹X (estimated)`. Positions and Performance show net P&L, with gross and charges in the tooltip. Home and Invest subtract those charges from net worth. The Practice source line is `Practice account, after estimated charges`.

### Fixed

- **Closing the app in market hours.** The app could take 30 seconds to stop while Practice orders ran in Rust. It now stops in a second or two.

- **Order rate capped at 10 per second per exchange.** Place, modify and cancel share one order budget for each broker on each exchange, so NSE and BSE orders through one broker each get 10 per second. The eleventh in that second is refused with HTTP 429, and the first words name the action: "Regulation · Not placed. Limit is 10 orders per second per exchange. Retry in 1 second.", "Regulation · Not modified. Limit is 10 orders per second per exchange. Retry in 1 second." or "Regulation · Not cancelled. Limit is 10 orders per second per exchange. Retry in 1 second." Practice place, modify and cancel use the same cap, counted against the Practice budget. NFO and CDS orders count as NSE, and BFO and BCD as BSE. A modify or cancel that carries no exchange is charged to the exchange of the order it changes, and when that order is not known it is charged to both the NSE and the BSE budget. A broker default, workspace override or settings change can lower it but cannot raise it or switch it off: a higher value or 0 is saved and applied as 10, with a warning in the log. The API Rate Limits panel accepts more than 0, up to 10, for Orders/s and shows "Max 10 orders per second per exchange. Higher rates need exchange registration." A data limit of 0 turns off FlintTrade's own limiter for that category. Broker limits still apply.

- **Dated F&O hours and BSE freeze values.** NSE and BSE equity derivatives close by session date: 15:30 until 2026-08-02, 15:40 from 2026-08-03 to 2026-12-06 under the closing auction rules, and 15:45 from 2026-12-07; an index contract stops at 15:30 on its expiry day. `flint.toml` lists the same windows. Order admission, the scheduler, Practice, the timings API and the terminal clock use the close for the date being traded or simulated. The BSE freeze values (SENSEX options 1,000, SENSEX futures 500, BANKEX options 900, BANKEX futures 600, SENSEX50 options and futures 1,800) come from BSE notices 20230621-48, 20230526-54 and 20231201-16. When the broker sends no freeze quantity, an order above one of them is refused whole in Live and Practice, like an NSE index: "Max 1,000 per order for SENSEX. Place smaller orders." The refusal names the underlying, for example "Max 1,755 per order for NIFTY. Place smaller orders." A freeze quantity sent by the broker is used ahead of the table. The values are compared with the order quantity in units, so with a lot of 20, 1,000 is 50 lots.

- **One lot table.** The option chain no longer keeps its own lot table, which had stale values and fed the Greeks. The option chain, Greeks, analysis routes, Ditto mirror sizing and backtests all read the single lot lookup: the instrument master where it lists a contract, otherwise the built-in fallback. The fallback FINNIFTY lot is 60. A test fails if a second lot table is added. A symbol with no lot in either source, such as SENSEX when the instrument master has no row for it, now has no lot size instead of a lot of 1. Lot-based Ditto mirroring, lot-sized order commands and the index strategies refuse the order rather than size it at one unit. Straddle P&L analysis reads the same lookup instead of assuming a lot of 50. The options strategy check reads the lot from the instrument master only, refuses an underlying the master doesn't list, and refuses a lot size that disagrees with it. A test fails if a guessed lot default is written into the code. Each refusal reads "Not placed. The lot size for <name> isn't verified.", including a lot-sized order command, which used to return nothing. Quick Trade no longer treats a missing lot as 1: Buy and Sell stay disabled and the panel shows "The lot size for <name> isn't verified." The options strategy check answers HTTP 422 for an unknown or mismatched lot, and a mismatch reads "Lot size N doesn't match NIFTY. Use 65."

- **Expiry dates come from the contract list.** Expiry Countdown and the chart's OI overlay read expiry dates from the exchange's contract list, the same list the option chain uses, instead of assuming a Thursday expiry. NIFTY contracts show their Tuesday expiry and SENSEX contracts their Thursday expiry, and a holiday-shifted expiry shows the date the list carries. Expiry Countdown can switch between NIFTY and SENSEX and shows each date as, for example, "Expires Tue 24 Nov". When the list cannot be loaded it shows "Couldn't load the NIFTY expiry list." (or SENSEX) and no guessed date. The NIFTY and SENSEX toggle buttons are full-size touch targets. The OI overlay profiles the nearest listed contract and stays empty when no contract is listed.

- **Practice stop wakes waiting observers.** Stopping a Practice run records the stop, releases its lock, and only then signals observers. An observer that already holds the publication signal and needs that lock is not left waiting for the quote-read allowance.

- **Mode chip follows the session.** After a session is restored, the mode chip shows the mode in that session before the desk paints. A saved mode in the browser is only a cache and is written after the session mode is assigned. It does not override the session. Unlocking with a PIN keeps the restored mode and does not change the server mode. A session whose mode is missing or not one of Example, Practice, or Live shows Unavailable, and no order is sent. Connected (read) stays a broker status.

- **Unavailable is not Example.** When the session mode cannot be confirmed, the Scalper and the line above the widgets say Unavailable and ask the operator to sign in again or reload. That copy does not say Example or Sample. Example appears only for an example or demo session.

- **Connected (read) is a broker status.** The mode chip shows Practice, Live, Example, or Unavailable. The mode menu lists Practice and Live. A read-only broker connection is reported on the broker status, including the Status menu.

- **Workspace log teardown.** Building the backend again in the same process closes the previous workspace log only while that file is still the one the handler opened. A descriptor that is already gone does not abort startup. A descriptor number the kernel has given to another file stays open.

- **Uncertain order outcomes.** A submit whose response was dropped, timed out, or came back without a definitive broker or engine result says "Order status unknown. Check Orders before trying again." The order pad, positions, and other submit surfaces do not show that as a rejection and do not offer a retry. A cancel that was only acknowledged says "Cancellation requested". "Order cancelled" appears only after the order status is confirmed cancelled. Practice and Live use the same sentences. The order API, the practice agent, and the MCP order-intent result add `order_outcome` and `reason` beside the existing status. A retry still cannot create a second order while the dispatch ledger holds an unknown write.

- **Uncertain Forever orders.** A dropped or timed-out GTT place or modify says "Order status unknown. Check Forever Orders before trying again." It does not offer a retry and it is not sent again on its own. A lost GTT cancel says "Cancellation requested" and is remembered, so a later trigger read can settle it. "Order cancelled" appears only after that read says the trigger is cancelled. A later triggered or filled row does not keep the pending-cancel line and does not say the order was cancelled. The forever-order cancel and modify results carry the same `order_outcome` and `reason` values as the other order surfaces.

- **Forever cancel after reload.** A dropped, lost, or timed-out GTT cancel stays pending for the signed-in tab session, and only for the account and mode that requested it. Reloading the terminal still shows "Cancellation requested". Signing out removes that pending cancel, so signing in again on the same tab does not bring it back. A complete Forever list that no longer contains the trigger also removes it. A failed, partial, or stale list does not. "Order cancelled" appears only after a later trigger read says the trigger is cancelled. A later triggered or filled row clears the pending line and does not say the order was cancelled. The dispatch ledger's duplicate-order protection is unchanged.

- **Lost order replies on every write path.** A submit whose reply was dropped, timed out, or came back as a server error now says "Order status unknown. Check Orders before trying again." on the Action Center approval, Super and Conditional order writes, and Smart Order routing, with no Retry. The approval API marks a refusal that never reached the broker with `dispatch_outcome: refused_before_dispatch` and `retry_safe: false`. A smart route stops after a slice whose outcome is unknown, does not send further slices, and the job reports `order_outcome: unknown`. The autonomous agent does not resend an entry, exit, or square-off for a symbol whose last order outcome is unknown.

- **Cancellation requested, not cancelled.** Bracket, Super, Conditional trigger, and Smart Order cancel replies report `order_outcome: cancel_requested` and say "Cancellation requested". In the Orders widget, an acknowledged or lost cancel says "Cancellation requested" for each order, survives a reload in the same tab, and the order's own Cancel and Modify stay disabled. "Order cancelled" appears only after a newer order read shows that order CANCELLED; confirming one pending cancel never confirms another. A complete order list without the order shows "No longer in Orders. Check order history." and does not say it was cancelled. Signing out clears every pending line, and a mode or broker-account switch hides it. A stored value that fails validation is discarded.

- **Fast-path order lock.** Option-chain Buy All and Sell All, and Scalper buttons and hotkeys, send one place request per contract at a time, so a double-click or a fast double hotkey sends one order. When the reply is lost, that contract's Buy and Sell stay disabled with "Order status unknown. Check Orders before trying again." and an Open Orders link beside them, and Orders lists the order as unknown. A lost submit stays locked until a complete order read that started at least 5 seconds after the loss settles it, either with the order or without it. One order read is scheduled 5.1 seconds after the loss so the lock settles promptly even when the market is closed. A definite refusal does not lock.

- **One order per intent on the Order Pad, Positions, Quick Trade, and DOM Ladder.** These tickets share the fast-path lock. A double submit sends one place request. After a lost reply, the Order Pad keeps "Order status unknown. Check Orders before trying again." and Open Orders beside a disabled Buy, and that line stays on screen. Sell and Close for that instrument stay disabled. Positions keeps Square off and Close disabled for that contract, and Practice exit-all does not resend that row. A lost Live exit-all keeps its Confirm disabled. Quick Trade disables Buy and Sell, and the DOM Ladder disables every price on that contract. Each stays locked until that same order read settles it. The X and C hotkeys report a lost exit-all as status unknown and a lost cancel-all as "Cancellation requested", and a second X while an exit-all is in flight sends nothing. An approved AI Chat order whose reply was lost reports the unknown sentence, not "Order failed".

- **Per-leg order outcomes.** Every order result that carries `order_outcome` now also carries `leg_outcomes`, one value per leg (`entry`, and `target` and `stop_loss` when the order has them), each `unknown`, `confirmed`, or `absent`. A single-leg order reports only its entry leg. A Bracket cancel reports each leg on its own, and a leg that was never placed is `absent`. Agent tool results carry the same field. A lost submit kept in the terminal records the same per-leg outcome and a key generated for that one order intent; the key is not sent to a broker.

- **Lost Bracket legs are unknown, not failed.** A Bracket whose entry or exit leg reply was lost after it reached the broker now returns HTTP 502 with `order_outcome: unknown`, `retry_safe: false`, and the message "Order status unknown. Check Orders before trying again." Its `leg_outcomes` name each leg: a lost entry is `unknown` and its exit, which is not sent, is `absent`; a lost exit is `unknown` beside a `confirmed` entry. A lost exit no longer asks for a manual exit order, which could double it. Placed and refused Brackets report `leg_outcomes` too. In the Scalper, a lost Bracket leg locks that contract with the unknown line and an Open Orders link, and the terminal keeps the reported per-leg outcome with the lock. In Orders, a Bracket with a placed entry and a lost stop-loss shows an "SL unknown" chip whose tooltip reads "Entry placed · Stop-loss status unknown".

- **Strategy Monitor unknown process.** When an uploaded strategy's process tree cannot be read, the monitor shows Unknown and keeps the runner's ownership flag on the row itself. A missing or unrecognised state is not shown as Stopped. Confirmed running and stopped reports stay on those labels. A strategy list that fails to load says so, and an empty list still says no strategies are configured. Start, pause, and stop controls stay unavailable on this preview.

- **Strategy status reasons.** Uploaded strategy status adds a stable reason: idle, running, leader_exited, tree_unreadable, exit_nonzero, exit_clean, exit_missing, or cleanup_unproven. When the runner holds a strategy, the status also includes that lifecycle: ACTIVE, PAUSED, STOPPED, or ERROR. The Strategy Monitor shows Paused for a paused lifecycle. Unknown stays Unknown. A runner whose process tree cannot be read, or that still holds ownership, is not shown as stopped and is not treated as free.

- **Illegal strategy lifecycle moves.** Starting, pausing, resuming, or stopping a strategy from a state that does not allow that move raises an error. A second start of a runner that is already running still returns without raising.

- **NSE F&O Muhurat session.** Sunday 8 Nov 2026 opens for F&O 14:20–15:40 IST. Equity and indexes use the normal-day close: non-CAS cash to 15:30, CAS names 14:20–15:15, closing auction 15:20–15:35. Currency and commodity run 14:20–15:30. Equity after-market orders are collected until 14:03 IST. A missing special-session record stays closed.

- **Broker sessions are not available in the terminal.** Broker-account
  mutations — `/v1` account and auth writes, native connect / login /
  set-primary / delete, OAuth start and callback, and the other guarded
  account-authority routes — return a stable `503` with
  `{error: broker_account_cutover_unavailable}`. Native HTTP account and
  market-data reads return `409` with zero provider calls. The terminal still
  calls those routes, so Setup → Brokers and Settings → Brokers show that
  response rather than a working native session. Example runs on sample data
  without a broker. Practice fills market orders on stocks and futures at the
  live price from a connected broker. Live order placement stays disabled
  unless it is explicitly unlocked and every safety layer passes. Service connections
  remain inert only.

- **Desk routes, one Practice place path, and desk polling.** `/positions`,
  `/holdings`, `/monitoring`, `/schedules`, and `/glossary` open the screen
  that owns that book. `/login` opens sign-in. Practice places go through
  the admitted order route only; Settings does not place. A Practice market
  order with no live price is refused. The Trade book starts
  open. Desk reads pause while the tab is hidden and back off after HTTP 429.

- **Laya chip, runtime key, and snapshot launch.** The desk polls
  `GET /api/v1/ping` every 1.5 seconds. That ping reconciles the pid
  file, the key file, and the runtime record the same way an order
  does, so the chip and the order gate read the same state. A
  command-line stop or start shows on the chip by the next 1.5-second check.
  After Start Laya, until that ping confirms the new state, the chip
  says Checking in the neutral colour and the popover says Checking
  Laya…. It does not show a stale Ready during that wait. An admitted
  place while the chip is not Ready or Degraded also shows Checking
  until the next ping. A confirmed
  first load still says Still loading. A place refused with exactly
  "Laya is Down. New orders are paused until it's Ready. You can still close positions." sets the chip to
  Down on that response. The refusal line is unchanged. When
  `LAYA_API_KEY_FILE` names `<workspace>/runtime/laya/api.key`, `start`
  replaces that file and does not treat it as missing. A different path
  that is not there still refuses with "The Laya API key file is
  missing." A model already in the standard Hugging Face cache is
  accepted. When that file is the cache symlink
  `snapshots/<revision>/model.safetensors`, the launch path is the
  snapshot file, not the blob. A blob path is still refused. An admitted
  Practice place with an empty note skips the model and writes one
  decision-log line, `effect=clamp` with `failure=note_absent` and no
  proof. When this run's record stood in, each model allow keeps its own
  `effect=allow` `proof=runtime` line.

### Added

- **Opt-in Laya decision sidecar for place admission.**
  After the hard rules, the sidecar may deny or clamp a place only. It
  cannot raise a quantity or overturn a rule refusal, and it does not
  place the order. Laya starts Down. A ping does not invent Ready.
  Live stays fail-closed until a qualification record uses
  LIVE_DECISION evidence for the exact model revision, weight digest,
  and policy version. When Laya is actually Down, every mode is refused
  with "Laya is Down. New orders are paused until it's Ready. You can still close positions." A Practice
  refusal never says Live. A Live place without that qualification,
  while Ready or Degraded, says "Laya isn't qualified for Live yet.
  Practice orders are available." Opt in with
  `python -m flinttrade_core.laya_runtime install` or `start`.
  The CPU install pins `torch==2.14.0+cpu`, `laya==0.3.21`,
  `huggingface_hub==1.33.0`, and `tqdm==4.70.1`
  in the Laya install constraints file (no extras; the install requirement
  is still `laya[serve]==0.3.21`). The download progress class subclasses
  that pinned `tqdm.auto.tqdm`. Torch is installed first from the CPU
  index, and the managed Laya process can share the base interpreter with FlintTrade.
  `LAYA_PORT` defaults to 8000. The host stays `127.0.0.1`.
  It is not Ready by default. A first start with the checkpoint missing
  or incomplete downloads the commit named by `[checkpoint] revision`
  (not the model repository's default branch) into `runtime/laya/staging`.
  That download sets `HF_HOME` to `<workspace>/runtime/laya/hf-home` and
  `HF_HUB_DISABLE_XET=1`, so transfer logs stay out of the shared cache.
  FlintTrade hashes the files there against the `[checkpoint]` and
  `[checkpoint.manifest]` pins, and on a full match moves that directory
  onto `runtime/laya/checkpoint` before the offline launch. When a new
  pin replaces a checkpoint already on disk, the next start downloads it
  the same way and the current copy stays in place until the new files
  match. On a full match that checkpoint is renamed aside to
  `checkpoint.old-<random>` in the same runtime directory, staging is
  renamed onto `checkpoint`, and the old copy is deleted. If that second
  rename fails, the old checkpoint is renamed back, the chip is
  `download_failed`, and the managed Laya process does not start. While the download
  runs, including a pin change, the status word is Downloading (neutral
  colour), not Still loading or Down, and the chip reads "Downloading the model · 1.2 of 3.4 GB".
  The model is about 2.37 GB, and that size is reported once.
  There is no separate Updating label. Orders are refused with
  "Laya is Down. New orders are paused until it's Ready. You can still close positions." A dropped
  connection, a partial download, or a failed swap is `download_failed`
  ("Can't download the model"; tooltip "Check your connection, then
  Start Laya again.") and deletes only the staging directory. That chip
  stays `download_failed` even when an older snapshot is still on disk,
  whether that snapshot would be `wrong_revision` or `unverified`.
  `unverified` stays when this start did not download. `wrong_revision`
  is only a complete download whose files
  do not match the pin, a snapshot already on disk that this start is not
  replacing, or a running managed Laya process that reports another revision or digest.
  Leftover staging directories and `checkpoint.old-*` copies are removed
  at the start of `start` once a checkpoint is in place, with no chip change and
  no message. If `checkpoint` is missing after a crash between the two
  renames, the last `checkpoint.old-*` name is restored and checked
  against the pin.
  The managed Laya process does not start on files that do not match the pin, including
  that restored copy. The managed Laya process always runs offline. When its health
  document leaves the revision empty, FlintTrade fills the pinned
  revision from the verified manifest, so the chip leaves Still loading.

- **Shared symbol bus from Watchlist.**
  Selecting a symbol in `/trade` Watchlist retargets
  Chart, Option Chain, and Scalper to that symbol —
  no retype. Keyboard retarget is optional later.
  Example retarget is allowed. Disclosure stays the
  Mode honesty line, not a widget Sample chip.
  An empty watchlist never silently retargets.

- **Option Chain OI profile + PCR strip.**
  The Option Chain strip shows OI profile + PCR for
  the selected expiry/symbol. Example does not invent
  live OI. The Mode honesty line is the disclosure —
  there is no Sample chip on the chain strip. An empty
  expiry is an honest empty, not zeros-as-data.

### Changed

- **Home and Invest net worth, greeting, benchmark legend, and Example markers.**
  Home and Invest share one total: ledger cash, including blocked
  margin, plus holdings at market value, plus open positions. Opening
  an F&O position does not reduce the total by its margin. A Practice
  round trip at an unchanged price leaves it at the starting cash, for
  example ₹10,00,000. Options add signed market value. Futures add
  unrealised P&L. Dhan marks from the mark-to-market average, or from
  `costPrice` when that average is absent. Kotak Neo marks an open
  future from the open-leg average. Practice marks a future from the
  entry price. An estimated futures mark shows `≈`. Dhan does this for
  `costPrice`. Kotak Neo does this for an open future. Practice never
  does. The mark clears when that position is flat or the average
  arrives. The tooltip and `≈` sit on the Home Net Worth amount, the
  Known Total amount, and the Open Positions value. The Invest
  Dashboard label `Net Worth (Cash + Holdings + Positions)` carries
  the tooltip, and `≈` sits on the amount under it. Available Funds
  shows that `≈` with no tooltip. Dhan's tooltip, when the average was
  missing, is
  `Approximate. Your broker didn't send an average price for NIFTY-JUN2026-FUT, so profit or loss from earlier days may be counted twice.`
  Neo's is
  `Approximate. The price for NIFTY25JUNFUT is estimated from the open position's average, so profit or loss from earlier days may be counted twice.`
  Several positions of one kind say `N futures positions` instead of
  the symbol. The screen-reader name is `Net Worth, approximately …`.
  Allocation percentages are not marked. Home allocation stays on the
  Example split until funds, holdings, and positions have all loaded.
  Home and Invest both wait for the position book before they publish
  the total. The sample book does not. While that book is pending or
  has failed, Home shows `—` and does not draw cash alone. A negative
  total is the number, for example `-₹50,000`, or `≈ -₹50,000` when
  the mark is approximate. Home derives each open position's P&L
  percent from cost, and shows `—` when cost is missing or not above
  zero.
  The greeting uses the saved display name, then the username, and
  stays plain `Good morning` (or afternoon or evening) until a name
  is known. It never uses `Trader`. On Benchmark, real holdings use
  `Your holdings (unrealised)` instead of
  `Your Portfolio (since first buy)`. An empty book stays
  `Your Portfolio`. Example holdings stay `Your Portfolio` with an
  Example label, and the hard-coded index returns keep the Example
  chip. Dashboard Net Worth, Available Funds, Invested Value, and Day P&L
  show the final formatted value on the first frame in every mode, with
  no count-up from zero, including `≈`, `-₹50,000`, and `—`.
  The sample Dashboard XIRR is the inline `XIRR` figure plus
  one Example chip. Portfolio Allocation on that sample dashboard omits
  its broker sentence and does not carry its own Example chip. There
  is no Portfolio XIRR card. On sample figures, Net Worth reads
  `Example equity and cash. Connect a broker to see yours.`; the
  allocation label is `Allocation` with the Example chip. Equity
  Holdings and Cash leave their notes blank, and those rows do not
  carry their own Example chip. In Example, Baskets show one Example
  chip while quotes are loading and after they have loaded. ETFs show
  one Example chip and `Example prices. Connect a broker for live quotes.`;
  Practice and Live keep the live quote wording. Sector's header reads
  `Example sector split. Connect a broker to see yours.` and the footer
  reads `Example data. Not from your holdings.` Social shows exactly one
  Example chip. The sample XIRR chip and the Net Worth allocation chip
  paint only on example data. The Benchmark chip stays in Practice and
  Live. A connected
  book keeps the live equity sentence,
  `Allocation (live assets only)`, and `Live from broker`. Mutual
  Funds on example data reads
  `Example NAVs · as of 10-Sep-2026`. Example order review confirms
  with **Continue**. Practice review keeps **Confirm simulation**.


- **Desk Laya chip follows the current mode.**
  Practice shows sidecar Ready, Degraded, Down, Still loading, or
  Checking. Live shows Live-facing status. "Not qualified for Live" is the tooltip
  and the popover line when Live lacks qualification. Ping
  publishes Live-facing `laya`, sidecar `laya_practice`, and
  `laya_live_qualified`, plus a reason code and port. During the first
  load the chip says Still loading and does not read Down. Orders stay
  refused with the Down sentence. A port clash says which port is in use.
  The Live Blocked strip follows Live-facing
  Down only. It mutes Live place and Position Mirror start. Practice
  is not muted by that strip. Clicking the chip opens a popover with the
  plain-words reason, the link "How to start Laya"
  (`docs/USER_GUIDE.md#start-laya`), and an operator-only "Start Laya"
  button. The chip tooltip carries
  `python -m flinttrade_core.laya_runtime start`. Reason codes are
  `not_started`, `stopped`, `port_in_use`, `still_loading`,
  `downloading` (Downloading the model · 1.2 of 3.4 GB),
  `download_failed` (Can't download the model),
  `unreachable` (Unreachable), `wrong_revision` (Wrong model version),
  `unverified` (Can't verify the model), `key_rejected` (Can't reach
  Laya), and `key_missing` (The Laya API key file is missing.). A health
  check does not replace `key_missing` with Not started. When
  `LAYA_API_KEY_FILE` names `<workspace>/runtime/laya/api.key`, `start`
  replaces that file and does not treat it as missing. A different path
  that is not there still refuses with that same sentence.
  `downloading` has no Next line. The `download_failed` tooltip is
  "Check your connection, then Start Laya again." A signed-in operator can start the managed Laya process from the popover
  (`POST /api/v1/laya/start`); the chip then says Checking in the
  neutral colour, and the popover says Checking Laya…, until the ping
  confirms Ready, Degraded, or a reason other than `not_started`. A
  confirmed first load still says Still loading. A dead managed Laya process is reaped
  and reported Stopped. A clamp says "Not placed. Laya allows
  up to N." with Place N and Cancel, and never auto-places. Place N
  sends that quantity, and the Practice review panel shows it. A Down
  refusal is "Laya is Down. New orders are paused until it's Ready. You can still close positions." and
  does not show a quantity ceiling. A Live place that
  is not qualified says "Laya isn't qualified for Live yet. Practice
  orders are available." The Order Pad note is the collapsed line "Add a
  reason (optional)" under Quantity. Once open, the field's accessible
  name is the same. Under a denial, the server reason is named
  "Laya decision" inside one alert (`role="alert"`). That alert is the
  only live region. The reason line is not its own status. A place with
  no note still gets
  Laya's policy decision: Practice clamps and Live denies. It is not a
  hard reject. Desk place
  surfaces go through this admission.

- **GTT is refused on every submit route.** `"variety": "gtt"`, in any
  case or separator spelling, is HTTP 422 `gtt_unsupported` on place,
  routed place, exit-all, and a bracket, before Laya, SafetySystem, and
  any broker call. The message is `Not placed. GTT orders aren't supported right now.`
  No submit route reaches a broker forever or super-order endpoint. The
  Kotak Neo adapter refuses a `gtt` place. Order Pad keeps GTT visible and
  disabled, with the tooltip `GTT orders aren't supported right now.`
  `POST /api/v1/orders/forever` does not place: a valid body is HTTP 501
  `Orders are placed through /api/v1/orders/place.` A Live bracket with
  exactly one stop-loss or one target submits on
  `POST /api/v1/orders/bracket` after admission. Practice on that route is
  HTTP 403 `practice_unsupported`. A broker-held variety, a stop-loss and
  a target together, and a trailing stop are refused before admission. A
  second exit on the same broker account, while this desk's exit on that
  contract is unfilled, is HTTP 409 `exit_pending`: `Not placed. An exit for <symbol> is already pending. Wait for it to fill, or cancel it and try again.`
  The row keeps **Exit pending**. The Live hold is
  for that broker account. When the broker
  order book cannot be read, that refusal is HTTP 409
  `exit_orders_unreadable`: `Not placed. Broker orders for <symbol> are unavailable. Reconcile them before another exit.`
  A signed-out reset with no
  authenticator enrolled reads `Sign in to reset this account. You'll
  need your password.` With an authenticator enrolled it reads `Sign in
  to reset this account. You'll need your password and authenticator
  code.` Recovery asks for an authenticator code only once one is
  enrolled.

- **Session auth and probes.** A session JWT on
  `Authorization: Bearer` or `X-FlintTrade-Token` passes the global check.
  An API key on `X-FlintTrade-Token` does not. A reduce-only close can be admitted while
  new orders are paused. PIN unlock replaces the session token. Reset of
  a finished account needs a session and the password. A wipe ends other sessions. Practice restore marks fills and leaves them out
  of the Laya, strategy, benchmark, and training readers. `GET /healthz`
  and `GET /readyz` are public and return status only.

- **First-run Setup resume, Start over, and a fixed vault step count.**
  Reloading `/setup` mid-flow resumes the
  unfinished setup session. **Start over (deletes this unfinished
  operator)** deletes that unfinished operator and restarts at step 1.
  A workspace data wipe is not required for either path. When the vault
  is already secured on this machine, the vault step is skipped and the
  count is fixed from the start: **Step 1 of 2 - Create operator**, then
  **Step 2 of 2 - Practice desk**. That path never shows "of 3". On that
  Practice step only, **Your vault is set up and secured on this
  machine.** appears above **Open Practice desk**. When the vault is not
  yet secured, Setup still shows **Step 1 of 3 - Create operator**,
  **Step 2 of 3 - Vault**, and **Step 3 of 3 - Practice desk**. After
  Setup completes, `/setup` does not restart step 1. A signed-in
  operator is sent to `/trade`. A signed-out operator sees **Setup is
  complete. Sign in to open the desk.** with **Sign in** as the primary
  button. Refs #297.

- **AI Chat Practice + native live-read context.**
  When an LLM is configured, AI Chat may use Practice
  SandboxEngine fills and native live-read feeds for analysis.
  Suggest stays labelled illustrative.
  Chat never shows green **Connected** without a real LLM.
  AI does not place Live orders — Live place stays fail-closed.
  Measure later: profitable alphas are not a release criterion.
  This does not lift the native broker HTTP freeze. Refs #254.

- **Desk chrome: one TopBar + one ticker + flex shell.**
  Dual TopBar index slots are replaced by one dedicated
  scrolling TickerStrip under TopBar. TopBar keeps Mode,
  status, and overflow — not a second quote rail. Three
  Settings/Tools entries collapse into one Tools overflow
  menu plus at most one primary Settings entry. App chrome
  is a flex column: TopBar, then the operator status strip when
  one is showing, then the Mode honesty line, then TickerStrip,
  then the route body.
  Trade ships first; the same shell then rolls to Invest,
  Automate, Learn, and Ditto. Not a silent widen of
  Compact-only-on-Trade, and not a big-bang
  rewrite.

- **Mode vocabulary and Trade desk density.**
  Example is sample data. Practice and Live are the Modes.
  Example Order Pad uses Example Buy / Example Sell; Practice
  keeps Practice Buy / Sell; Live uses Place BUY/SELL Order.
  TopBar session chips (Continuous · CAS · Matching ·
  Post-close · Closed) stay session status.
  Comfortable is the new-install default. Compact Trade at
  ~1280 and wider keeps chart, order pad, and positions
  primary, with ticker, tool ribbon, and watchlist /
  indices collapsed behind one desk-tools toggle. Selecting Compact on Trade at ~1280 and wider always
  starts with that disclosure collapsed.
  At most one primary banner (Example sample > Practice sample >
  Live risk > feed disconnected). External-action gates stay fail-closed
  for Example. Phone product and the marketing site are unchanged.

### Fixed

- **Ticker venue badges match the marquee.**
  Pinned badges follow the venues that feed the tape: NSE, BSE, and
  MCX on the default tape, and NFO when an F&O symbol feeds. A venue
  with no feeding symbol is omitted. Symbols that do not resolve to a
  venue show **Unavailable**. An empty tape omits the badge strip.
  The marquee runs continuously when motion is allowed. With
  `prefers-reduced-motion: reduce`, the tape freezes and shows
  **Reduced motion**. The Sample freshness chip may stay; it must
  not hide venue honesty.

- **Tools Quick Settings on the Trade desk.**
  Tools → Quick Settings opens density, theme, and similar controls
  without leaving the desk. Tools → Settings still opens the full
  Settings route for deep pages (Monitoring, brokers, auth). Compact
  Trade keeps Quick Settings on the TopBar when the tool ribbon is
  collapsed. Dropping Quick Settings so only full Settings remains
  fails desk-first. Refs #279.

- **Docs: correct GTT proxy, Practice walkthrough, and Live safety path.**
  `USER_GUIDE` Practice walkthrough no longer treats Example
  Buy as a sandbox Positions/Orders fill.
  `API.md` no longer claims `/orders/gtt-*` is gated like
  regular Live place — those verbs return HTTP 501 after unlock
  and do not place. `POST /api/v1/orders/forever` does not place.
  `API.md` documents
  `GET /api/v1/advisor/status` `source` (`env` / `stored` /
  `default`). `ARCHITECTURE.md` mode-guards Practice to
  `SandboxEngine` and runs L1–L5 only on Live.
  `DEVELOPER_GUIDE.md` no longer says every order is checked
  by L1–L5: those layers are Live-only. Practice goes to
  `SandboxEngine`. Example placement is `mode_blocked`;
  Example Buy is a local fill.

- **Restore Connected honesty on `/ai`.**
  LLM readiness is global config truth (stored Settings
  `#llm` plus explicit `advisor/status`), not Mode-derived.
  Example and Practice share one source. A blank stored
  provider plus the empty→ollama default is **Not
  configured** / **Not installed** — never green
  **Connected**. An explicit `LLM_PROVIDER` env-only
  setup stays **Connected** when `advisor/status` reports
  it usable. Composer stays gated until a provider is
  actually configured.

- **Connected badge matches LLM install state.**
  `/ai` Chat (AI Hub) follows the real LLM status from
  Settings → AI / `#llm`, including Managed Ollama
  install state — not a green **Connected** while
  Settings shows **Not installed**. Managed Ollama
  **Not installed** shows **Not installed** (warning
  badge, not green) with a primary **Open Settings → AI**
  CTA to `/settings#llm`. Unconfigured stays
  **Not configured**. Composer input and Send stay
  disabled until the runtime is installed and
  configured — the same bar as Settings. A provider
  string of ollama is not Connected while the managed
  runtime is absent. A configured-but-broken probe still
  shows **Error** / **Disconnected** with Retry.
  Signals **Live** / **Polling** stay separate from
  Chat LLM readiness.

- **Authed `/home` skips password Welcome Back.**
  `/home` is the canonical Home / Welcome dashboard.
  A signed-in operator who opens it (address bar,
  refresh, or same-tab bookmark) sees the same Home
  as SPA nav (sidebar, Alt+H, TopBar) — not the
  password Welcome Back gate. That gate stays on
  `/welcome` for unauthenticated visitors only.

- **Leverage tab content or honest empty.**
  `/settings#leverage` shows real leverage content when
  the broker snapshot is available. When leverage cannot
  be shown — unsupported broker, missing snapshot, or
  load failure — the pane shows the honest empty
  `Leverage settings unavailable.` plus **Retry**.
  Selecting the Leverage tab never leaves a highlighted
  tab over a blank content pane.

- **Kill All fail-closed when risk runtime unavailable.**
  Whenever the Ditto risk runtime is unavailable —
  including Example `/ditto` Risk — **Kill All
  Positions** stays muted and disabled. Helper:
  `Risk runtime unavailable — Kill All disabled.`
  The control is never the armed red emergency CTA
  in that state. The backend rejects a Kill All if
  the UI slips. Live and Practice with a live
  runtime and managed accounts still keep the
  armed control (empty-account disarm is
  ).

- **Log refs no longer create a missing workspace.**
  A cold `log_ref` salt cache no longer calls
  `workspace_dir()` in a way that mkdir's the default
  workspace. Isolated callers (explicit-path TOTP
  stores) stay off the default pair.

- **Example Schedules Pause gated for sample jobs.**
  Example `/automate` → Schedules seeded jobs: the
  Mode honesty line owns disclosure — no extra
  Sample chip once Pause is gated. Seeded
  Example jobs show status Sample/Demo (or muted),
  not a production-looking Active badge. Pause on
  those jobs is disabled, with title helper `Example
  schedule — control unavailable`.
  Practice/Live jobs keep Pause/Resume. The backend
  rejects Example pause/resume with `mode_blocked`.

- **Example Stock Baskets disable demo Edit/Delete.**
  Example `/invest#basket` seeded cards (NIFTY IT,
  Banking, and any other sample set): the Mode
  honesty line owns disclosure — no card-level
  Sample chip. Bare ₹ / P&L under that banner is
  acceptable once actions cannot look live.
  Edit and Delete on seeded Example baskets are
  disabled, with title helper `Example basket —
  editing unavailable`. User-created
  Practice/Live baskets keep full Edit/Delete.
  Empty Example is an honest empty or a clearly
  labelled sample set.

- **Feed-freshness honesty.**
  Example disclosure is the Mode honesty line.
  Widgets also label Sample/Example fallback figures. Per-symbol
  ticker Sample chips are optional. The Market
  Clock freshness chip appears only when that
  widget is mounted. Practice / Live still need
  TopBar or the ticker: Live · Delayed · Sample
  (and muted Stale / Unknown plus age when
  known). Silent-stale is a fail. Feed provenance
  stays separate from Example and from the Practice and Live
  Modes (Mode honesty).

- **Resource Hub User Guide first-open honesty.**
  Example `/learn` → Resource Hub → User Guide shows
  `Loading document…` while the local backend/doc
  settles — never a red backend error on a cold race.
  A timeout or race is a muted soft fail:
  `Document isn’t ready yet.` plus a primary **Retry**
  (one automatic retry is allowed). Hard fail copy
  `Couldn’t load this document from the local backend.`
  plus **Retry** appears only after retry is exhausted.
  Order Safety Notes already loading in the same
  session does not mark User Guide permanently broken.

- **Holdings badge matches the visible table.**
  Practice/Example `/invest` → Holdings with no broker
  shows `N holdings` for the rows currently in the table
  — never `0 holdings` over a populated sample table.
  Dashboard and "N stocks" use the same N. Practice waits
  until the holdings query has settled empty before the
  sample fallback, so a cold load does not flash the
  wrong N. Dashboard `Net Worth (Cash + Holdings + Positions)` uses the
  same shared demo book as Holdings. There is no Sample
  chip on the Holdings table or header. When the sample
  book is shown — Example always, and Practice after that
  empty settle — Holdings and Dashboard keep `DemoBanner`
  (`Showing sample data — connect a broker for live data`)
  in Example as well as Practice. Example also has the
  Mode honesty line (`Example data. No broker is connected and no orders are sent.`). The Practice Mode
  line (`Practice — simulated fills, no real money.`) does not call that book sample;
  `DemoBanner` is the required Practice disclosure for it.
  A broker read failure shows muted `Failed to load holdings`
  plus `Refresh` —
  never `0 holdings`, `No holdings`, or a sample table
  under a failed load. A connected broker with no
  positions shows `0 holdings` and an honest empty state
  (no sample table under a zero badge). Connected
  positions use the live count only.

- **Example Execution Logs mode honesty.**
  Example `/automate` → Execution Logs shows the muted
  empty state `No execution logs for Example. Switch to Practice or Live to see real run history.`
  and never the outage line on a healthy sample session.
  Practice/Live with a 200 OK and 0 rows use
  `No execution logs for this date.` — not an outage.
  The red `Failed to load logs. Backend may be offline.`
  copy (with Retry) is reserved for a real load failure.
  Loading shows a spinner / `Loading logs…` and never
  flashes the outage line.

- **SEBI CAS session clock / TopBar phases.**
  TopBar market-status chips are Continuous · CAS ·
  Matching · Post-close · Closed (one active).
  Tooltip/title is the window, e.g.
  `CAS · 15:15–15:35 (as of Aug 2026)`. When
  equity F&O still runs after cash continuous ends, a
  secondary `F&O open · till 15:40` chip appears.
  Market Clock follows Continuous (~09:15–15:15)
  → CAS 15:15–15:35 → Matching → Post-close
  15:50–16:00. Non-CAS cash still continuous to
  15:30. Cash is never green "open" after 15:15;
  CAS is not Closed. Flat "Market open until
  15:30" and "VWAP last 30 min" closing-price
  copy are gone. The September 2026 consultation
  stays out of the UI.

- **Position Mirror Start fail-closed gate.**
  Example `/ditto` → Position Mirror Start stays
  muted and disabled when unavailable — never
  the primary green armed CTA. Example is
  always disarmed (sample-only). Helper:
  `Mirroring is blocked for Example. Switch to Practice or Live with broker accounts connected.` Practice stays disarmed
  — the backend is Live-only. Helper:
  `Mirroring requires Live with broker accounts
  connected.` Live enables Start only with a
  source selected, at least one target, and
  broker accounts ready. Missing source/targets:
  `Select a source account and at least one
  target to start mirroring.` A successfully
  empty account list: `Connect a source and at
  least one target account to start mirroring.`
  Pending and failed account fetches stay muted
  with `Loading accounts...` / `Could not load
  accounts.` and never look like an empty
  connect state. The backend rejects Example,
  Practice, or incomplete starts
  (`mode_blocked` or equivalent).

- **Example Scalper fail-closed order path.**
  Example `/trade` → Scalper is disarmed —
  Buy CE / Sell / 1-CLICK never open Confirm
  Order and never place. Buy/Sell stay disabled.
  Helper: `Orders are blocked for Example. Switch to Practice or Live with a broker connected to trade.` 1-CLICK stays
  OFF / disabled; title `One-click is unavailable
  for Example`. Sample quote preview is allowed;
  Confirm BUY / Confirm SELL chrome is not.
  Practice and Live use Confirm only when the
  mode allows it and a gateway is configured.
  The backend rejects Example orders with
  `code: mode_blocked` if the UI slips.

- **OI Chart shares Option Chain expiries.**
  Example `/trade` Analysis layout → maximize OI Chart
  now shares Option Chain expiries for the
  symbol/exchange. A non-empty list shows the
  expiry control; charts and statistics cover
  only the selected expiry (the chain’s
  selection when both widgets are open;
  otherwise the nearest listed). Example sample
  expiries stay listed. The Mode honesty line is
  the disclosure — expiries are not badged Sample.
  No expiries or no OI is an honest empty —
  `No expiries for this symbol` or `No OI for
  this expiry` — with no bars and no PCR/max-pain
  stats, never “No expiries” over fake charts.

- **Watchlist LTP / % change use ticker sample quotes.**
  Example `/trade` → Watchlist with Sparkline + LTP +
  % change checked now paints those column headers
  and cells. LTP and % change read the same sample
  quote source as the ticker tape (Jotai tick atoms
  from the Example demo feed) for NIFTY, BANKNIFTY,
  SBIN, RELIANCE, HDFCBANK, and any other symbol on
  that feed. The Mode honesty line is the disclosure.
  Missing quotes show `—` (or a brief `…` while the
  first fetch is in flight), never silent blank
  chrome. Unchecking a column hides it; checking it
  again shows the sample value or the honest empty.

- **Options Builder Net Debit and Max Loss share a position ₹ basis.**
  Example `/lab` Options Builder now shows Net
  Debit/Credit, Max Loss, and Max Profit on a
  shared position ₹ basis. Net Debit/Credit is
  the signed premium × lots × lot size. Max
  Loss and Max Profit are expiry-payoff results
  (intrinsic at the strikes, strike width, or
  unlimited) scaled to that same position basis
  — not premium × lots × lot size on every card.
  For a long call, Max Loss equals the Net Debit
  (the premium paid for the position). A muted
  sublabel `₹X per lot · N lots · lot size L`
  sits under those figures and is never the only
  number. Header and Legs chips use the same
  position basis as Payoff. When lots differ and
  a single per-lot breakdown cannot be formed,
  the primary figure is tagged `position` —
  never two unlabelled ₹ on mixed bases.
  Blank premiums still show `—`.

- **Backtest headline P&L vs trade-log.**
  Example `/lab` backtest results now show labelled
  dual metrics. **Total Return (%)** is initial
  capital → final equity (including a forced last-bar
  close), with subtitle `Initial capital → final
  equity`. Live `total_return` percentage points are
  not passed through `fmtPct` a second time.
  **Net trade P&L (₹)** sums Trade Log `net_pnl`
  when present; if `net_pnl` is missing the card is
  labelled **Trade log P&L** with `Gross — net P&L
  not in result` rather than calling a gross sum net.
  When that sum matches the equity change, a quiet
  `Reconciles with trade log` note appears; when
  they diverge (fees, open marks, partial fills)
  both numbers stay visible with
  `Trade log sum ≠ equity change — fees / open
  marks`. Monthly P&L stays trade-based so the
  chart matches the log.

- **Learn Glossary Lot Size freshness.**
  Example `/learn` → Glossary → Lot Size now teaches the
  Jan 2026 NSE-cycle index lots — NIFTY 65, BANKNIFTY 30,
  FINNIFTY 60, MIDCPNIFTY 120 — with an explicit “as of”
  date and a Verify on NSE link to circular NSE/FAOP/70616
  (3 Oct 2025). Stale `NIFTY=25` / `BANKNIFTY=15` copy is
  gone. Learn market facts that exchanges revise must ship
  dated, not as forever hardcodes. Independent of #213.

- **Performance follows the Review date range.**
  Trade Review **Performance** uses the same date range as
  Log and the other Review tabs. Changing Review dates
  updates Performance. A visible **Review range** | **YTD**
  control keeps YTD as an explicit choice; the active chip
  always shows the effective window (for example
  `YTD · 01 Jan–11 Sep 2026`). Opening Performance no longer
  auto-jumps to YTD. An empty range or no fills is an honest
  empty for that window, not a quiet YTD fallback. Metrics
  cover the labelled window up to the journal's 1,000-fill
  analytics page; a larger window is disclosed rather than
  silently sliced.

- **Heatmap Group by Exchange shows labelled group bands.**
  Example `/trade` Positions → Heat → Group by Exchange (and
  Group by Sector) now draws a labelled band per group: a
  name chip (`NSE`, `NFO`, …) plus an optional exposure
  sublabel, with a stronger gutter than the leaf-tile
  borders. A single group still carries its label. Positions
  with no exchange metadata show `No exchange groups in these
  positions` instead of an undifferentiated treemap. Flat
  stays leaf-only, with no group chrome.

- **Example Mutual Fund NAVs no longer claim a daily AMFI feed.**
  Example data on `/invest#mutual-funds` labels the fixture
  `Example NAVs · as of 10-Sep-2026` and drops “Updated daily
  after market close.” The sample date was refreshed once so
  the as-of is not months stale; it does not auto-update.
  Practice and Live keep the daily-update sentence when the
  live AMFI feed is in use.

- **Options Builder Example Long Call no longer looks zero-risk.**
  Example `/lab` Options Builder now treats a blank premium as
  unknown: Payoff summary cards show `—` and
  `Enter premium to model payoff` instead of modelling ₹0.
  The Long Call template seeds the Example sample-chain ATM CE
  LTP, labelled `Sample premium — edit to model`, so Max Loss
  and breakeven follow maths on a non-zero cost.
  Typing an explicit ₹0 still uses that maths and warns
  `Premium is ₹0 — payoff treats cost as free`.

- **Security PIN requires exactly six digits.**
  Example `/settings#security` keeps New and Confirm as digits-only
  fields with `maxLength` 6. Set/Change PIN stays disabled until the
  account password is present, both fields are exactly six digits,
  and they match. Blurring a field with 1–5 digits shows
  `PIN must be exactly 6 digits`; blurring Confirm when both are
  filled and different shows `PINs do not match`. A five-digit value
  no longer looks valid. `POST /v1/auth/pin/set` still rejects
  anything that is not `^\d{6}$`.

- **Progressive TopBar collapse at ~390px.**
  The terminal chrome no longer clips workspace, status, or ticker
  behind a horizontal TopBar scroll at about 390px. Logo mark, the chip
  (Example, Practice, or Live), and compact session/status stay
  visible and tappable. The ticker strip hides first (default off
  under ~480px). Workspace, account, Tools, search, fullscreen, and
  clock move into a More overflow menu with hit targets of at least
  44px. Workspace and ticker stay reachable via More; no control is
  clipped and unreachable.

- **Suggest recommendations refresh when mood changes.**
  Example `/ai` Suggest treats market mood as a filter, not a draft.
  Changing mood (chip or **Next mood**) immediately replaces the
  recommendation list and the selected mood chip from one mood
  state. A previously focused strategy card is cleared, so a prior
  mood's card (for example Iron Condor after leaving Sideways)
  cannot remain. An empty mood + risk match shows an honest empty
  state with **Try another mood**.

- **Honest unconfigured LLM state on `/ai`.**
  `/ai` Chat probes `advisor/status` (including Example /
  `demo-user`) and aligns the badge and composer with Settings
  `#llm` hydration — not a stale local store, and not an
  env-default `configured: true` while Settings looks empty.
  Unconfigured shows a warning **Not configured** badge, empty
  **LLM not configured**, a primary **Open Settings → AI** CTA to
  `/settings#llm`, and an outline **Retry**. When a leftover
  transcript hides that empty state, the header still offers
  **Retry** and **Open Settings → AI**. Returning to Chat after
  saving Settings → AI re-checks readiness. The composer input and
  Send stay disabled, so there is no send-then-`no reply` path. A
  configured but broken probe shows **Error** / **Disconnected**
  with Retry — never a green Connected. Signals **Live** /
  **Polling** stay separate from Chat LLM readiness. Do not add a
  fake Connected sample advisor in Example; any later demo replies
  must be labelled **Sample replies**.

- **Telegram Send Test stays enabled in Example.**
  Example `/automate#settings` Telegram Alerts now disables Send Test
  and keeps the prefilled message as a preview-only sample. Helper:
  `Telegram tests are blocked for Example. Switch to Practice or Live with Telegram configured to send a real test.`
  Practice and Live enable Send Test only when Telegram is configured;
  otherwise the control stays disarmed with "Configure Telegram first".
  The backend rejects Example test sends with `mode_blocked`.

- **P&L columns unusable at ~390px.**
  Example `/trade` Positions and Invest Holdings switch to stacked
  cards below 480px, so each row shows symbol, quantity, LTP, P&L
  and P&L% on one screen. The wide nowrap table no longer clips
  those figures off-screen behind a tiny scrollbar.

- **Invest deep-link hash tabs ignored on load.**
  Opening `/invest#holdings` (and the other Invest tab hashes)
  now selects the matching tab on load. A direct `#holdings`
  URL no longer falls back to Dashboard.

- **Duplicate Watchlist widgets from Add widget picker.**
  Example `/home` Add widget no longer adds a second Watchlist when
  one is already on the dashboard. Already-present widget types are
  disabled or hidden in the picker; choosing Watchlist focuses the
  existing card instead of duplicating it.

- **Home greeting uses local evening at noon IST.**
  Example `/home` greets from the Asia/Kolkata clock, so ~12:01 IST
  is Good afternoon (or Good morning before noon), not Good evening
  from a non-IST browser clock.

- **Chart stays stale when timeframe selector changes.**
  Example `/trade` timeframe buttons now refresh the chart
  series and visible range to match the selected interval.
  Switching 5m → 1D no longer leaves candles and intraday
  timestamps on the prior range, or a brief blank that stays
  stale.

- **Empty Monitors has no Strategy Builder/Lab CTA.**
  Example `/automate` Monitors empty state now includes an
  "Open Strategy Builder" link to `/lab`. Operators no longer
  have to find Strategy Lab independently from copy-only text.

- **Settings `#llm` load failure with no recovery.**
  Example `/settings#llm` no longer treats a demo or unconfigured
  session as a broken load. It shows an empty LLM state with Retry
  and guidance that Example cannot persist LLM secrets. Live still
  fail-closes on a real load error to protect a saved configuration,
  and now offers Retry.

- **Kill All Positions armed on empty Example Ditto dashboard.**
  Example `/ditto` Risk Dashboard with ₹0 totals and no accounts
  listed now disables Kill All Positions and shows an empty
  state. The control is no longer a bright red armed emergency
  CTA on an empty dashboard. Live and Practice with managed
  accounts still keep the armed control.

- **Practice orders in Example without a live broker.**
  Example `/trade` Order Pad Practice Buy opens the Practice review and
  records a sample fill — no live broker is required. Live still
  uses the gated `placeOrder` path and still requires a broker
  connection. Native broker freeze is excluded.

- **Daily Sign In 2FA field while authenticator is deferred.**
  Login Sign In probes `/auth/status` every time it is shown and hides
  2FA unless `totp_enabled` is explicitly true. A stale Welcome
  `totpRequired={true}` after Sign Out can no longer keep the field.
  Enrolment still requires TOTP; Live still needs enrolment plus PIN.

- **Duplicate zero placeholders on backtest metrics.**
  Example `/lab` backtest headline metrics (Sharpe ratio, max
  drawdown, win rate, profit factor) now show a single formatted
  value. The leftover count-up `0.00` / `0.00%` beside the real
  figure is gone.

- **Zero-premium long-call payoff (unbounded max profit + breakeven).**
  Options Builder Payoff now summarises expiry P&L from strike kinks
  and the right-hand slope, not the ±15% chart sample. A zero-premium
  long call shows Unlimited max profit, max loss equal to the premium
  (₹0), and breakeven at the strike. Paid-premium long calls and
  other unbounded legs (short calls, straddles) use the same rule.

- **Trade Review date filter and mangled timestamps in Example.**
  Example `/trade` Trade Review now clips the Log to the committed IST
  date range (the same predicate as the sample-journal badge) and
  renders fill timestamps as `D Mon YYYY HH:MM:SS` with a literal
  space, so `13 Apr 26` can no longer glue onto `14:55:42`. Live and
  Practice still use the journal/tradebook path; only the shared IST
  format and range helpers changed there.

- **Example /ai chat produces no assistant reply.**
  `/ai` and the floating tutor now share one advisor chat path:
  a short status probe (including Example/sample-data), SSE
  streaming, then the non-streaming fallback. A missing LLM, an
  unreachable backend, an empty completion, or an SSE error
  becomes a visible assistant error instead of a blank bubble.
  Empty assistant placeholders are no longer persisted, so a
  reload cannot restore the silent blank. The 45-second stream
  budget is first-token only: once a token arrives, a longer
  healthy completion is not aborted mid-reply. Native broker
  freeze is excluded. MF Optimizer and AI suggestions + deploy
  are unchanged.

- **Unfinished Setup recovery without the authenticator.**
  **Try with example data** marks a durable Example session so `/home`
  survives a refresh. **Start over** wipes the unfinished account via
  the account-create setup JWT, so a lost QR seed is recoverable
  without the TOTP secret. Daily-login session tokens cannot wipe the
  account. Daily login is password-only until an authenticator is
  enrolled. Live still needs that authenticator and the PIN.

- **Strategy Lab stays empty after AI Deploy.**
  Deploying a suggestion from `/demo-app/ai` (for example “Trend EMA
  Crossover”) opens `/demo-app/lab?strategy=TrendEMACrossover`. Strategy
  Lab now hydrates the Backtest selector from `?strategy=`, keeps a
  linked registry key in the catalogue when the loaded list does not
  include it, and enables Run Backtest once a strategy is selected.
  Sample demo backtests are unchanged; a Lab opened without the query
  is unchanged.

- **Invest dashboard holdings count vs listed sample stocks.**
  On `/demo-app/invest` the sample dashboard header now uses the example-data
  holdings book (`getDemoHoldings`) as its count source, so the
  badge matches the listed sample stocks and the Holdings tab. Live and
  Practice still read the live book — an empty funded account stays at
  0.

- **Remaining homepage nav overflow at ~390px.** After
  #180, the primary nav wrapped without clipping Contribute, but at
  about 390px four chips still packed onto the first row and left
  “Demo (example data)” cramped against Docs/API. Below 480px the marketing
  nav now uses two-across chips with slightly smaller type and tighter
  padding, so every primary label stays on one line with slack. The
  900px wrap from #180 is unchanged.

- **Docs page summary duplicated as first body paragraph.**
  On `/docs*` routes the page summary no longer appears twice. The
  generator still lifts the first body paragraph into frontmatter for
  SEO, but marks `hideDescription` when that extract matches the opening
  body paragraph. The docs page skips `DocsDescription` unless the page
  opts in with a distinct subtitle (fail-closed if the flag is missing).

- **Primary nav overflow clips Contribute.** The marketing
  header no longer uses a shrinking `overflow-x: auto` row below 900px.
  Primary links wrap without shrinking, so Contribute and the other
  destinations stay fully visible on phones around 390px.

- **Dependabot qs and fflate (medium).** `qs` 6.15.2 (via `http-server` →
  `union`) is overridden to 6.16.0, clearing GHSA-4mjr / GHSA-px8p. `fflate`
  0.6.10 (via `three-stdlib`) is overridden to 0.6.11, clearing GHSA-x5fp.
  No new allowlist entries.

- **Node audit blockers on main.** Newly disclosed HIGH/CRITICAL advisories
  against the existing lock (next Windows/AVIF RCE, maplibre-gl XSS,
  `@xmldom/xmldom` name-injection/ReDoS, sharp libheif, js-yaml merge-key
  DoS, and four fast-uri host-confusion/SSRF issues) are cleared by real
  version bumps: next 16.3.4, and overrides for fast-uri 4.1.4, js-yaml
  4.3.2, sharp 0.35.4, maplibre-gl 6.8.0 and `@xmldom/xmldom` 0.8.15. No
  new allowlist entries.

- **Production systemd install.** `infra/scripts/setup-production.sh` hardcodes
  `/opt/flinttrade` (the prefix `flinttrade.service` already uses), refuses
  `FLINTTRADE_DIR`, symlink targets and non-git trees, and requires Python
  >= 3.12 before creating `$INSTALL_DIR/.venv`. The unit exports
  `FLINTTRADE_WORKSPACE_DIR=/opt/flinttrade/.flinttrade` so Workspace writes
  stay inside `ReadWritePaths`, `FLINTTRADE_BACKEND_PORT`, and starts
  `python -m flinttrade_core.app` with every workspace package on
  `PYTHONPATH`. First-time setup (and later deploys) build
  `packages/apps/terminal/dist` with the pinned pnpm and run
  `python -m flinttrade_core.cli init --provision-master-password` as
  `www-data`, so the non-interactive backend can start and serve the UI.
  Checkout-mode normalisation skips `.flinttrade` and `data` so hardened
  `0600` secrets stay owner-only. Code and `.venv` stay root-owned; only
  runtime workspace/data/log paths are `www-data`. `infra/scripts/deploy.sh`
  updates that tree with `sudo git` and does not take ownership.



- **Workspace path unification.** Nineteen modules resolved their own storage as
  the literal `~/.flinttrade` instead of asking `flinttrade_core.workspace`. On
  Linux that happens to be the workspace, so it never failed in CI; on macOS
  (`~/Library/Application Support/flinttrade`) and Windows (`%APPDATA%\flinttrade`)
  every one of them wrote to a second, invisible directory that the rest of the
  app did not read and the uninstaller could not find. Affected state included
  the TOTP secret store and its install key, the trade journal and its
  screenshots, saved presets, keyboard shortcuts, quantity-freeze limits, the
  pending-order approval queue, the watchlist, expiry and FII/DII stores, and the
  operator's own FlowBuilder flows, trained signal models and strategy files.

  Every module now resolves its path inside a function body at call time, so
  `FLINTTRADE_WORKSPACE_DIR` and `FLINTTRADE_HOME` are honoured on every
  construction rather than frozen at import. On a default install each artefact
  is **copied** into the platform workspace once, under a cross-process lock; the
  pre-workspace original is left untouched, so the upgrade is reversible. Where a
  workspace copy already exists it wins and no merge is attempted — an
  approval-queue merge could dispatch the same order twice. The TOTP store and
  its install key move as one unit, verified by a decrypt round-trip before the
  legacy pair is trusted, and the trade journal moves with its screenshot
  directory or not at all. Migration probes are skipped entirely when a workspace
  environment override is in force.

- Both uninstallers now enumerate every pre-workspace dropping written directly
  at `~/.flinttrade/<name>` — flows, models, strategies, journal screenshots,
  presets, the TOTP pair and the remaining stores — as named `--purge`/`-Purge`
  candidates. They were deleted before, but only as part of the managed root, so
  the confirmation list never mentioned the operator's own strategy code.

- `FlowBuilder` and the trade journal no longer fall back to a home-directory
  path when `flinttrade_core` cannot be imported. A broken install now fails
  loudly and the affected routes degrade to 503, instead of silently opening an
  empty shadow store.

### Changed

- Vulnerable ChromaDB persistence is replaced by FlintTrade's local
  SQLite/NumPy vector store. Existing vector directories are deliberately not
  auto-migrated because Chroma's on-disk index and embedding space are not
  compatible with the replacement. If `chroma.sqlite3` is present, FlintTrade
  refuses to create `flinttrade_vectors.sqlite` beside it: the database and
  vector-segment files are left untouched, RAG stays disabled, and agent
  learning uses its logged in-process fallback. To recover existing lessons or
  custom documents, export them with the previous release. To intentionally
  start empty, move the complete legacy directory aside as a backup before
  restarting; do not delete individual segment files. Each collection now
  persists one embedding dimension and refuses mixed-width writes after the
  first vector, inner-product distance stays unnormalised, and shutdown joins
  the optional background RAG indexer before closing the store.

- The traffic and latency observability logs (`traffic_log.duckdb`,
  `latency_log.duckdb`) are not migrated: they are disposable, and both were
  already workspace-routed in production. On macOS and Windows their history
  restarts from empty.

### Security

- **Clear-text secret logging in service-connection tests.** CodeQL
  `py/clear-text-logging-sensitive-data` alerts
  [#420](https://github.com/churtlabs/FlintTrade/security/code-scanning/420)
  and
  [#421](https://github.com/churtlabs/FlintTrade/security/code-scanning/421)
  flagged `packages/core/core/tests/test_service_connections.py` for passing a
  `secret_version` object to `logger.debug`. The redaction contract still
  asserts that binding identity and supplied credential material never appear
  in `str`/`repr`, public DTOs, exception text, or captured logs; the logger
  now receives only the masked `ServiceSecretVersion(<redacted>)` fixture.

## [0.0.1] — 2026-07-23

Clean-slate baseline. Pre-1.0, pre-usable, and marked as a pre-release: anything
may change without notice until the project reaches a stable 1.0.0.
