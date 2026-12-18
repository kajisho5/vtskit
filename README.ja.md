<p><img src="docs/images/logo/lockup-dark.svg" alt="vtskit" height="56"></p>

# vtskit

Python だけで DVD-Video をオーサリングし、dvdauthor の代わりになるライブラリです。IFO ファイル、VOB のナビゲーションパック、メニュー、字幕、アングルブロック、DVD のナビゲーション命令（dvdauthor の命令言語からの変換も）まで、VIDEO_TS を自前で書き出します。dvdauthor が同じものを書く範囲では、バイト列は dvdauthor と一致します（[いまあるもの](#いまあるもの)）。[oncemore](https://github.com/kajisho5/oncemore) は [oncemore#90](https://github.com/kajisho5/oncemore/pull/90) からこれでディスクを書いています（アングルは [#91](https://github.com/kajisho5/oncemore/pull/91) から）。

## なぜ作るか

今、オープンソースで DVD をオーサリングするには dvdauthor を使うしかありません。dvdauthor は古く、マルチアングルのように、そもそも作れないものもあります。ffmpeg は DVD 用の映像ファイルを書けますが、中のナビゲーションパックは空のままです。

vtskit は、他のツールが土台にできる、完成したテスト済みの書き出しライブラリを目指します。Blu-ray における [bdmvkit](https://github.com/kajisho5/bdmvkit) と同じ位置づけです。

## 計画

[oncemore](https://github.com/kajisho5/oncemore) から段階的に作り、各段階を同じ再生テストで確かめます。詳しい計画は [oncemore#75](https://github.com/kajisho5/oncemore/issues/75) にあります。

1. **タイトルセットを書く処理（まず通常のタイトル）**：VOB（1 GiB ごとに分割）、そのナビゲーションパック（PCI / DSI）、VTS の IFO と BUP を書き、同じタイトルを dvdauthor が書いたものと比べます。oncemore のタイトルが持つナビゲーション命令（pre・post・セル命令。言語ではなく数値で受け取る）を書く小さなエンコーダも含め、実際のディスクで dvdauthor のタイトルセットと置き換えられるようにします。
2. **マルチアングルのタイトル**（dvdauthor では作れない）：アングルブロックのインターリーブと、それに合わせた VMG のタイトル表・タイトルセット属性。
3. **メニュー、VMG、DVD のナビゲーション命令の変換器**を作ります。
4. **oncemore から dvdauthor を外します。**

通常のタイトルを先にするのは、dvdauthor の出力と項目ごとに比べられるからです。周りのタイトルセットが正しくないうちは、アングルブロックを確かめられません。

**入力：** oncemore のエンコーダが作る MPEG-2 プログラムストリーム（ffmpeg の `-f dvd`。2048 バイトのパックで、GOP ごとにナビゲーションパックがあり、その PCI と DSI は空）。字幕がある場合は spumux で加えたもの。vtskit はナビゲーションパックの中身を埋め、ほかのパックの位置は変えません。ただし詰め物だけのパック（spumux が残すことがある）は、dvdauthor と同じく取り除きます。

**独自に実装します：** DVD-Video の規格書そのものは公開されていません（DVD FLLC が秘密保持契約のもとでライセンスしていました）。vtskit は形式についての公開資料をもとに書きます。

* [DVD-Video information](https://dvdnav.mplayerhq.hu/dvdinfo/)（IFO、PGC、PCI / DSI、命令セット。作者は規格書を見ずに書いたと明記）
* [Inside DVD-Video](https://en.wikibooks.org/wiki/Inside_DVD-Video)（Wikibooks、CC BY-SA）

資料に書かれていないことは、dvdauthor が書き出したバイト列を観察して決めます。dvdauthor・libdvdread・libdvdnav のソースは読みません。libdvdnav は、書き出したディスクを再生して確かめるテストにだけ、公開 API（`dvdnav.h` の関数宣言）を通して使います。

## インストール

vtskit は標準ライブラリだけの Python パッケージです（3.11 以降）。次で入ります。

```
pip install vtskit
```

リリースはバージョン番号で決まります。`pyproject.toml`（と `vtskit/__init__.py`）のバージョンがまだタグの無い番号で `main` に入ると、`.github/workflows/release.yml` がテスト・ビルド・タグ付きの GitHub リリース・PyPI 公開まで行います。バージョンを上げた PR をマージするだけで済みます（手で `v*` タグを打っても同じように動きます）。PyPI 側にはこのリポジトリとワークフローが trusted publisher として登録してあります。oncemore は vtskit をインストールせず、リリースの写しを `oncemore/_vendor/vtskit` として持ち、`tools/vendor.py vtskit --pypi <版>` で PyPI から取り込みます（新しいリリースが出た日には、oncemore 側でそのプルリクエストが自動で作られます）。

## いまあるもの

計画の 4 ステップがすべて入り、タイトル、メニュー、字幕、アングルのあるディスクを書け、dvdauthor の命令言語も変換でき、oncemore はこれでディスクを書いています。

* `vtskit.titleset`：タイトルセットを書きます。タイトルの VOB（タイトルごとに1本、1 GiB 未満のファイルに分割）にナビゲーションパックを埋め、VTS_nn_0.IFO と BUP を書きます。IFO には、ストリームの属性、各タイトルのチャプター、タイトルごとのプログラムチェーン（チャプターごとのプログラムとセル、バイト列で与える pre・post・セル命令）、タイムマップ、セルと VOBU のアドレス表が入ります。チャプターは dvdauthor と同じく、指定時刻に最も近い VOBU の先頭から始まります。LPCM 音声の属性には、パケットが示すとおりのサンプルあたりのビット数（16・20・24）とサンプリング周波数（48・96 kHz）を、dvdauthor と同じく書きます（dvdinfo lpcm.html）。0.6.0 より前は、どの LPCM も 16 ビット 48 kHz と書いていました。サブピクチャストリームの属性には、その中身を書けます（`Subpicture(lang, content)`：「forced」（強制表示）、「normal」、「large」、「children」、キャプション、監督のコメンタリー。SPRM 19 の値）。dvdauthor の `<subpicture content=...>` と同じバイト列で、0.7.0 からです。指定しなければ何も書きません。タイトルのストリームはメモリマップで読み、ナビゲーションパックだけを別に持ってブロック単位で書き出すので、数 GB のタイトルをメモリに抱え込みません。メニュー（`vtskit.menu`：Menu のストリーム、矩形・矢印キーの行き先・命令を持つ Button、セル、応答するリモコンキー）があれば、メニュー VOB も書きます。ボタンの光る部分はサブピクチャ（`vtskit.spu`。選ばれるまで見えないか、通常色で常に表示）、ボタン情報は全ナビゲーションパックのハイライト情報に入り、IFO にメニューの表が加わります。ストリームの無い Menu は命令だけのプログラムチェーンになります（dvdauthor の `<vob>` の無い `<pgc>`。飛ぶだけのタイトルメニュー、経路だけのルートメニュー）。メニューは指定したリモコンキー（root、audio、subpicture、angle、ptt）に応答し、dvdauthor と同じく、root メニューの無いドメインでは最初のメニューが root になり、チャプターメニューの無いタイトルセットには最初のメニューへ飛ぶだけのものが足されます。メニューは、終わる代わりに最後の絵をボタンが使える状態で止めておけます（`still`：1〜254 秒、または 255 か `"infinite"`）。これは最後のセルの静止時間として、dvdauthor が `<vob pause>` を書く場所に書きます。また、同じドメインのメニューのうちリターンキーで戻る先を指定できます（`up`：その番号）。これはプログラムチェーンの GoUp PGCN で、dvdauthor は書きません。ボタンのある 16:9 のメニューは、4:3 のテレビでもボタンの位置が合います。dvdauthor と同じく、ハイライト情報に表示のしかた（ワイド、レターボックス、パンスキャン）ごとのボタングループを持ち（3 つとも許すときボタンは 12 個まで、2 つなら 18 個まで）、vtskit はレターボックス表示用の 2 本目のサブピクチャを足します。光る部分とボタンの矩形をレターボックスの帯の中に縦に縮めたものです（パンスキャンのグループは、dvdauthor がパンスキャン用のストリームの無いときに書くのと同じく、ワイドのボタンをそのまま繰り返します）。16:9 のメニューはこれを使わないこともできます（`letterbox_buttons=False`。グループに収まらない数のボタンを持つときのため）。そのメニューは 0.4.2 と同じく、ボタン 36 個までのグループ 1 つで、レターボックス用のストリームを持たず、プログラムチェーンもレターボックス用のストリームを指しません。レターボックス用のストリームを持つメニューと同じドメインにあっても、dvdauthor と同じく、プログラムチェーンごとに自分のストリームを指します。`still`・`up`・`letterbox_buttons` のどれも指定しないメニューは、ボタンのある 16:9 のメニューを除き、0.4.2 と同じバイト列になります。タイトルには前後・上位のプログラムチェーン（`next_pgc`・`prev_pgc`・`up_pgc`）を指定でき、libdvdnav では post 命令の尽きたタイトルが次のプログラムチェーンへ続きます（dvdauthor はこれらを書きません）。タイトルは複数のパート（ストリームと、2〜9 本のストリームからなる `Angles` ブロック）の列にもできます。アングルブロックはディスク上でインターリーブされ、セルはアングルブロックとして印が付きます。シームレスのブロック（既定）はインターリーブユニットの終わりで切り替わり、ナビゲーションパックは各ユニットから全アングルの次ユニットを指し（SML_AGLI）、セルには「シームレスアングル」の印が付きます。途切れて切り替わるブロック（`seamless=False`）は、代わりに全アングルの同じ時刻の VOBU を指します（NSML_AGLI）。プレーヤーは NSML_AGLI があればそちらを使うので、埋めるのはどちらか一方だけです。インターリーブユニットの先頭がオープン GOP（前の GOP を参照する B ピクチャ。切り替え後は別アングルの GOP になる）のストリームは拒否します。タイトルには、その一部の区間に重ねるボタン（`vtskit.menu.TitleButtons`：開始・終了時刻、ボタン、ボタンを描くパレット番号）を付けられます。ボタンの光る部分は `vtskit.subtitles` で加える強制表示のサブピクチャで、ハイライト情報はその区間に再生される VOBU にだけ入り（2 つの区間が 1 つの VOBU の中で接するときは、その VOBU を長く占める方）、区間の開始・終了がハイライトの開始時刻・終了時刻・選択の終了時刻（dvdinfo の hli_s_ptm、hli_e_ptm、btn_sl_e_ptm）になります。dvdauthor はタイトルのボタンをタイトル全体に付けます（全 VOBU、終わり無し）。終了時刻を指定しないボタンはそれと同じものを書きます。dvdauthor と同じく、ボタンのあるタイトルは最初のボタンを選んだ状態で始まります（タイトル自身の pre 命令の前に SetHL_BTNN 1）。
* `vtskit.subtitles`：spumux のように、タイトルのプログラムストリームに字幕を加えます。各キューは 4 色までの絵を画面上の位置に置き、一定時間表示するもので、表示時刻の少し前にサブピクチャのパックとして入ります。キューは強制表示にもできます（`Cue.forced`：字幕をオフにしていても表示）。0.7.2 より前は、最後のパックに 1〜5 バイトの余りが出るユニット（字幕、またはメニューのボタンの光る部分）を書けませんでした（2014〜2018 バイト、4038〜4042 バイトなど）。余りがパディングパケットには足りないためです。今はその分を、spumux の出力で確かめたとおり、パケットのヘッダーに詰め物として入れます。それ以外のユニットのパックは以前と同じです。
* `vtskit.lang`：dvdauthor の命令言語（`jump title 2;`、`if (g5 != 0) { button = g5; }`、`call menu entry root;`）を、実行されるドメインに応じて、dvdauthor が書くのと同じ命令に変換します。oncemore のようにこの言語をすでに使うツールは、その文面をそのまま渡せます。複数命令のボタンは、メニューのボタンでもタイトルのボタンでも、プログラムチェーンの post 命令から振り分けて実行し、別タイトルセットのチャプターへのジャンプは dvdauthor の「jumppad」と同じく中継のプログラムチェーンを通ります。
* `vtskit.vmg`：ビデオマネージャ、VIDEO_TS.IFO と BUP を書きます。First Play の命令、タイトル表、タイトルセットの属性の写しが入り、タイトルメニューがあれば VIDEO_TS.VOB も書きます。`vtskit.titleset` と合わせて VIDEO_TS 全体を書けます。
* `vtskit.vm`：ナビゲーション命令（dvdinfo の vmi.html）を符号化します。ジャンプ・コール・リンク、システムレジスタと汎用レジスタ、そして `If` ブロックを dvdauthor が自分の言語を変換するのと同じ形で Goto 行に展開します。
* `vtskit.nav`：VOB のナビゲーションパックを埋めます。PCI（時刻）と DSI（VOBU と参照フレームの終端、0.5 秒から 120 秒先の VOBU の位置、音声と字幕の位置）。`vtskit.ps` がプログラムストリームを読みます。0.7.1 からは、パックを 512 個ずつまとめて読み、必要なスタートコードだけを見ます（スライスのスタートコードは 1 回の検索で読み飛ばします）。`vtskit.subtitles.mux` はストリームを 2 回でなく 1 回だけ読み、メモリマップしたタイトルはナビゲーションパックの間をマップから直接書き出します。字幕を多重化して書くタイトルでは時間がおよそ 3 分の 1 減り、タイトルセットを書くだけなら半分になります。出力のバイト列は変わりません（`tests/test_ps_identity.py` が合成したストリームの結果を 0.7.0 のものと照合します）。
* `vtskit.ifo`：IFO ファイルから、各タイトルの各チャプターがディスクのどのセクターから始まるかを読みます。
* `vtskit.plan`：長い番組（セッションの続く 1 日、1〜4 時間）を、エンコードの前に 1 枚のディスクへ割り付けます。1 行 1 セッションのチャプターリスト（「1:05:00 Panel」）と番組の長さから、DVD-5 か DVD-9（DVD-5 で足りればそちら）での映像の平均ビットレート、それが画質の下限（指定が無ければ 3.5 Mbit/s）以上かどうか、下回るときは警告と、足りない量（バイトと分）を返し、セッションごとのチャプターを `Title` に渡せる時刻で返します。音声トラック、字幕、ファイルシステムとメニューのための予備、安全マージン、ナビゲーションパック、パックのヘッダーを数に入れます。理由は [docs/adr/0001-bitrate-planner.md](docs/adr/0001-bitrate-planner.md) にあります。
* `tests/dvdnav_sim.py`：libdvdnav を ctypes で呼んでディスクを再生します（タイトル、チャプター、メニューとボタン、音声・字幕トラック、アングル）。

テストは同じタイトルを dvdauthor と vtskit に渡し、IFO と VOB が全バイト一致することを確かめます。NTSC と PAL、4:3 と 16:9、VOBU 先頭に乗るチャプターと乗らないチャプター、1 タイトルセットに 2 タイトル、言語付きの AC-3・LPCM・MPEG 音声、48 kHz と 96 kHz の 24 ビット LPCM（ffmpeg の pcm_dvd。libdvdnav も dvdauthor のものと同じに読みます）、B フレーム、短い GOP、40 秒のタイトル、字幕トラック、強制表示の字幕ストリームとキャプションのストリーム、2 つと 3 つのタイトルセット（3 つでは VMG の属性表が 2 セクタになる）。命令はどの形も、同じ文を dvdauthor が変換したバイト列と一致し、この言語で書いたディスク（命令だけのメニュー、複数命令のボタン、セル命令、2 つのタイトルセット）は IFO が dvdauthor と全バイト一致します。メニューは、全ナビゲーションパックのハイライト情報と IFO のメニュー表が dvdauthor（ボタンは spumux 製）と一致し、通常色のあるメニューのサブピクチャは spumux のユニットとバイト単位で一致します。静止するメニュー（無期限、数秒、2 つのセルの後のほう）は IFO のメニュー表が dvdauthor と全バイト一致し、ワイド用とレターボックス用の spumux のボタンを与えた 16:9 のメニュー（全表示、パンスキャン無し、レターボックス無し）は、ハイライト情報とメニュー表が dvdauthor と一致します。レターボックスのボタンを使わないメニューは、レターボックス用のストリームを持つメニューと並べても、レターボックス用のストリームの無い VOB に dvdauthor が書くのと同じサブピクチャの指定になり、どちらも libdvdnav で再生できます。vtskit が多重化した字幕は spumux のユニットと同じバイト列が同じ位置に入り、そのストリームから書いたタイトル（4:3 と、パンスキャン・レターボックスの有無それぞれの 16:9）は dvdauthor と一致します。タイトル全体に付けたボタン（うち 1 つは複数命令）は、VOB と IFO が dvdauthor と全バイト一致します（パレットを除く）。vtskit だけで書いた VIDEO_TS は、libdvdnav でタイトルとチャプターが順に再生され、命令でタイトル間を移動し、メニューのボタンは指定どおりの先へ進み、静止するメニューはボタンが使える状態で絵を止め、リターンキーは指定したメニューへ戻り、別タイトルセットのチャプターへのジャンプも着地します。アングルブロックのあるタイトルは libdvdnav で再生・切替でき、ナビゲーションパックの全ポインタが指すユニットに実際に着地し、切り替えをはさんで libdvdnav がプレーヤーに渡す映像を ffmpeg でデコードすると、どの絵も一度ずつ順に並び、ユニットの終わりから新しいアングルになります（dvdauthor はアングルを書けないので、据え置きプレーヤーでの確認が残っています）。タイトルの一部の区間に付けたボタンは、libdvdnav でその区間の VOBU でだけ選べ、命令どおりに動きます（`python -m unittest discover -s tests -t .`。必要な道具が無いテストはスキップします）。oncemore の vtskit への切り替え（ステップ 4）は [oncemore#90](https://github.com/kajisho5/oncemore/pull/90) と [#91](https://github.com/kajisho5/oncemore/pull/91) でマージ済みで、`vtskit/` の写しを `oncemore/_vendor/vtskit` として持ちます。

`vtskit.ifo` と `tests/dvdnav_sim.py` は [oncemore](https://github.com/kajisho5/oncemore) のもの（`layerbreak.py` と `tests/dvdnav_sim.py`。oncemore では GPL-3.0）で、作者がここでは LGPL-3.0-or-later で再ライセンスしています。

`python -m vtskit contract --json` で機械可読な契約（AI Video Production OS
レジストリの形）を表示します。パッケージ唯一のコマンドです。

## Rust 実装（一部）

`rust/` には vtskit の一部を Rust で書いた 2 つ目の実装があります（標準ライブラリだけで、ほかのクレートは使いません）。vtskit 自身の Python のソースから、同じクリーン実装の規則のもとで移植しました。oncemore の Rust 移行ロードマップのフェーズ 2 にあたり、まだ一部です。入っているものは全部そろっていてバイト単位で確かめてありますが、残りは Python だけにあります。

移植したもの：プログラムストリームの読み取り（`vtskit.ps`：パック、ピクチャ、音声、サブピクチャ。タイトルはメモリに読み込まずマップします）、ナビゲーションパックを埋める処理（`vtskit.nav`：PCI と DSI、検索用のポインタ、音声とサブピクチャの同期、インターリーブユニットとアングルのポインタ）、メニューの無いタイトルセットの書き出し（`vtskit.titleset`：複数パートのタイトル、チャプター、シームレスと非シームレスのアングルブロック、バイト列で与える pre・post・セル命令、静止、パレット、ストリームの属性、VTS_nn_0.IFO と BUP、タイトルの VOB。Python のコードが拒否する入力はすべて同じく拒否します）。

まだ移植していないもの：メニュー（`vtskit.menu`、`vtskit.spu`）、タイトルのボタン、字幕（`vtskit.subtitles`）、VMG（`vtskit.vmg`）、命令の符号化と変換（`vtskit.vm`、`vtskit.lang`）、`vtskit.ifo`、`vtskit.plan`。

Rust のコマンド `vtskit` は、`python -m vtskit` と同じく `contract [--json]` と `--version` を受け付け、移植した層のために 3 つのコマンドを持ちます。同じコマンドを `tests/parity_cli.py` が vtskit 自身の関数を呼んで Python で提供します。`scan STREAM [--packs]`、`fill STREAM OUT [--lbn N] [--uops N] [--chapter 秒 ...]`、`titleset SPEC.json FOLDER`（タイトルを JSON で書きます。書き方はそのファイルにあります）です。`tests/test_rust_parity.py` は両方を同じ入力で 213 通りのコマンドラインで動かし（合成したストリームとそれを壊したもの、ffmpeg で作ったストリーム：NTSC と PAL、AC-3・MPEG・LPCM 音声、B ピクチャ、字幕、アングル）、書いたファイル、標準出力、エラーメッセージが同じバイト列になることを確かめます。

```sh
cargo build --release --manifest-path rust/Cargo.toml   # rust/target/release/vtskit
cargo test --manifest-path rust/Cargo.toml
python rust/tools/bench.py --minutes 4                  # 1 本のタイトルで Python と Rust を計測
```

`rust/tools/bench.py` で計測しました（各回の中央値。Linux x86_64、4 CPU、Intel Xeon @ 2.10GHz、Python 3.13）。4 分の NTSC タイトル（188 MiB、7 回）では、読み取りが Python 0.73 秒・Rust 0.20 秒、メモリ上でナビゲーションパックを埋めて書き出すのが 1.08 秒・0.47 秒、30 秒ごとにチャプターを置いたタイトルセットの書き出しが 0.82 秒・0.23 秒でした。15 分のタイトル（705 MiB、3 回）では、2.29 秒・0.90 秒、4.07 秒・1.84 秒、2.91 秒・0.85 秒です。0.7.1 から Python のコードはスタートコードを C（正規表現）で探すので、差はおよそ 3 倍にとどまります。どちらもファイルの読み書きが大きな割合を占めます。

PyPI に出しているのも、oncemore が使っているのも、引き続き Python のパッケージです。Rust のクレートは公開していません。

## 支援する

vtskit は無料で、これからも無料です。役に立ったら [GitHub Sponsors](https://github.com/sponsors/kajisho5)（このリポジトリ上部の **Sponsor** ボタン）から開発を支援できます。不具合の報告も同じくらい助かります：[Issues](https://github.com/kajisho5/vtskit/issues)。

ロゴ・色・文章の決まりは [docs/DESIGN.md](docs/DESIGN.md)（英語）にあります。

## ライセンス

GNU Lesser General Public License バージョン 3 以降（[COPYING.LESSER](COPYING.LESSER) と [COPYING](COPYING) を参照）。
