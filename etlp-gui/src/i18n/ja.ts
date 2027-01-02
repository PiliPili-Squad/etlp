import { zhCN } from "./zh-CN";

export const ja: typeof zhCN = {
    ...zhCN,
    // Keys without a local translation yet: English fallback (see en.ts)
    net_local_service: "Local Service",
    net_http_token: "Media Access Token",
    net_http_token_desc:
        "Token required by remote playback (server_side_href) and /send_media_file; leave blank to disable remote media delivery. Never written to logs or diagnostics.",
    net_http_token_placeholder: "Leave blank if unused",
    net_allowed_hosts: "Allowed Hosts",
    net_allowed_hosts_desc:
        "Extra hostnames the local service accepts, e.g. a reverse-proxy domain. Ports, brackets and trailing dots are normalized on save.",
    net_allowed_hosts_placeholder: "nas.local:8096",
    trakt_state_refresh_pending: "Connected · refresh pending",
    trakt_state_reauth_required: "Reauthorization required",
    trakt_refresh_pending_desc:
        "The access token expired; the next sync will refresh it automatically.",
    trakt_reauth_required_desc:
        "The saved Trakt authorization is unreadable, belongs to another app, or has no usable refresh token. Please sign in again.",
    ov_pb_errors_title: "Recent playback errors",
    ov_pb_errors_chip: "Playback errors",
    ov_pb_errors_unread: "{count} unread",
    ov_pb_errors_clear: "Clear",
    ov_pb_errors_cleared: "Playback errors cleared",
    ov_pb_errors_clear_failed: "Failed to clear playback errors",
    ov_pb_errors_close: "Close",
    ov_pb_episode: "Episode {episode}",
    ov_pb_episode_unknown: "Episode unknown",
    pb_reason_player_missing: "Player executable not found",
    pb_reason_player_init_failed: "Player initialization failed",
    pb_reason_playback_parse_failed:
        "Failed to parse playback information: check the media server response or network",
    pb_reason_player_exited: "Player exited right after launch",
    pb_reason_spawn_failed: "Player process failed to launch",
    pb_reason_media_token_required:
        "Remote media requires a media access token in Settings",
    pb_reason_endpoint_in_use: "Player control endpoint is already in use",
    pb_reason_endpoint_owner_mismatch:
        "Player control endpoint belongs to another process",
    onboarding_bgm_saved_pending:
        "Bangumi credentials saved — the network is unavailable, validation will retry on the next sync",
    onboarding_bgm_user_required: "先に Bangumi ユーザー名 / UID を入力してください",
    onboarding_bgm_token_invalid:
        "Bangumi アクセストークンの検証に失敗しました。確認して再試行してください",
    onboarding_bgm_user_mismatch:
        "アクセストークンは有効ですが、ユーザー名 / UID がアカウントと一致しません",
    ov_addr_copy_failed: "ローカルアドレスのコピーに失敗しました",
    vp_filter_checking: "検証中…",
    ov_recent_sync: "最近の同期",
    ov_recent_sync_clear: "クリア",
    ov_recent_sync_clear_failed: "最近の同期履歴を消去できませんでした",
    ov_recent_sync_empty: "最近の同期活動はありません",
    ov_recent_sync_completed: "視聴完了同期",
    ov_recent_sync_backfill: "履歴バックフィル",
    ov_recent_sync_already: "視聴済み",
    ov_recent_sync_failed: "同期エラー",
    ov_recent_sync_open_mapping_tip: "Bangumi ID マッピングを開いてルールを追加",
    ov_recent_sync_multi_bgm: "{count} 件の Bangumi 項目",
    ov_recent_sync_movie: "映画",
    ov_recent_sync_backfill_eps: "補完 {range}",
    ov_recent_sync_plus_eps: "補完 {count} 話",
    sys_notifications: "通知",
    sys_sync_notify_mode: "同期結果の通知",
    sys_sync_notify_mode_desc:
        "Bangumi / Trakt の同期結果をデスクトップ通知で表示するかを制御します（1 セッションにつき最大 1 件に集約）",
    sys_sync_notify_off: "オフ",
    sys_sync_notify_failure_only: "失敗時のみ",
    sys_sync_notify_all: "すべての結果",

    // App
    app_name: "Kiseki",

    // Common
    add: "追加",
    add_placeholder: "入力して Enter で追加",
    open_dir: "フォルダーを開く",
    loading: "設定を読み込み中…",

    // Overview
    page_overview: "概要",
    ov_service: "ローカルサービス",
    ov_running: "実行中",
    ov_stopped: "停止中",
    ov_port: "ポート",
    ov_port_desc: "ローカルの待ち受けアドレス",
    ov_uptime: "稼働時間",
    ov_uptime_desc: "サービス開始からの経過時間",
    ov_address: "アドレス",
    ov_address_desc: "ローカルホストのみ",
    ov_config: "設定",
    ov_config_file: "設定ファイル",
    ov_config_file_desc: "表示するか、外部エディターで開きます",
    ov_edit_config: "設定を編集",
    ov_restart: "サービスを再起動",
    ov_restart_desc: "サービスを停止してリソースを解放し、最新の設定で再起動します",
    ov_about: "情報",
    ov_about_desc: "バージョン情報とオープンソースクレジット",
    ov_view: "表示",
    ov_start: "開始",
    ov_stop: "停止",

    // Toasts
    toast_started: "サービスをポート {port} で開始しました",
    toast_stopped: "サービスを停止しました",
    toast_restarted: "サービスをポート {port} で再起動しました",
    toast_start_failed: "サービスの開始に失敗しました",
    toast_stop_failed: "サービスの停止に失敗しました",
    toast_restart_failed: "サービスの再起動に失敗しました",
    toast_open_failed: "開けませんでした",
    sync_not_configured: "未設定です。先に各項目を入力してください",

    // Player
    page_player: "プレーヤー",
    pl_type: "プレーヤーの種類",
    pl_type_desc: "ローカルのメディアプレーヤーを選択します",
    pl_startup: "起動オプション",
    pl_fullscreen: "全画面",
    pl_fullscreen_desc: "プレーヤーを全画面モードで起動します",
    pl_mute: "ミュートで起動",
    pl_mute_desc: "ミュートで起動します（mpv --mute=yes）",
    pl_pretty_title: "タイトルを整形",
    pl_pretty_title_desc: "プレーヤーのウィンドウタイトルにサーバー名を付加します",
    pl_kill_start: "起動時に終了",
    pl_kill_start_desc: "起動時に既存のプレーヤープロセスを終了します",
    pl_path: "プレーヤーのパス",
    pl_path_desc:
        "任意。指定時はこのパスを優先起動し、空欄時は上のプレーヤー種類を PATH から検索します",
    pl_browse: "参照…",
    pl_path_error: "パスが見つかりません。入力を確認してください",
    pl_path_conflict:
        "このパスは {detected} を指しており、選択中の {selected} と異なります。起動時はこのパスが優先されるため、種類を確認するかパスを空にしてください",
    pl_path_unrecognized:
        "ファイル名から既知のプレーヤーを判別できませんでした。このパスを優先起動し、{selected} 用の引数を使用します",
    pl_progress_support:
        "進捗レポート：mpv / IINA は完全対応 — 再生中のライブ更新、終了時の再生位置の書き戻し、視聴済みマーク、Trakt / Bangumi 同期、エピソード単位の追跡に対応します。その他のプレーヤーは終了時に最終位置のみを書き込んで同期し、再生中のライブレポートはありません。VLC はシーズン全体を連続再生し、MPC と dandanplay は単一エピソード、PotPlayer の位置読み戻しは Windows 限定です",

    // Version prefer
    page_vp: "バージョン設定",
    vp_priority: "バージョン優先順位",
    vp_keywords: "バージョン優先タグ",
    vp_keywords_desc:
        "同一話数に複数バージョンがある場合、このリストの上位にタグが一致したファイルを優先します。例：「TeamX → GroupA → StreamB」の順なら、3バージョンが存在する場合はTeamXを選択；なければGroupA；以下同様",
    vp_keywords_placeholder: "例：TeamX、GroupA、StreamB",
    vp_playlist: "プレイリストのバージョン方針",
    vp_playlist_desc:
        "シーズンプレイリスト内の他の話数でのバージョン選択方法を設定します（現在再生中の話数は変更されません）",
    vp_playlist_follow_only: "現在のみ追従",
    vp_playlist_follow_with_prefer: "追従＋優先フォールバック",
    vp_playlist_prefer_only: "バージョン優先のみ",
    vp_playlist_prefer_only_empty_hint:
        "有効なバージョン優先タグが未設定のため、一時的に現在のバージョン追従にフォールバックします（キーワードを追加すると即座に有効になります）",
    vp_subtitle: "字幕の優先設定",
    vp_sub_priority: "字幕の優先順位",
    vp_sub_priority_desc: "字幕トラックのキーワードを順に照合します",
    vp_sub_priority_placeholder: "例：簡体字, CHS",
    vp_sub_extract: "バージョン横断で字幕を抽出",
    vp_sub_extract_desc: "現在のバージョンに字幕がない場合、他のバージョンから抽出します",
    vp_sub_extract_placeholder: "例：CHS, 簡体字",
    vp_limits: "プレイリストの上限",
    vp_max_eps: "セッションあたりの最大エピソード数",
    vp_max_eps_desc:
        "この上限に達するとエピソードは切り詰められます。0 または空は無制限を意味します（推奨：10〜100）",
    vp_filter: "バージョン指紋",
    vp_filter_desc:
        "現在再生中のファイルパスからバージョン特徴を抽出し「指紋」とします。同じ特徴セットに一致するエピソードのみプレイリストに追加され、シーズン全体が同一バージョンに固定されます。例：「TeamX|1080p」が現在のファイルに一致した場合、その両方を含むエピソードのみ対象（空欄で無効化）",
    vp_filter_placeholder: "例：|TeamX|1080p|CHS",
    vp_filter_valid: "有効な正規表現",
    vp_filter_invalid: "無効な正規表現",

    // Network
    page_network: "ネットワーク",
    net_proxy_http: "HTTP プロキシ",
    net_proxy_https: "HTTPS プロキシ",
    net_proxy_socks5: "SOCKS5 プロキシ",
    net_proxy_desc: "host:portのみ入力；完全なURLを貼り付けると自動検出；空欄で無効",
    net_proxy_https_desc:
        "暗号化（HTTPS）接続にこのプロキシを使用します；空にすると HTTP プロキシにフォールバック；形式は HTTP と同じ",
    net_proxy_socks5_desc:
        "すべてのプロトコルのトラフィックをプロキシします；HTTP トンネルのないネットワーク環境に最適；空にすると無効",
    net_proxy_enabled: "プロキシを有効化",
    net_proxy_enabled_desc:
        "無効にしてもURLは保存されすべての接続が直接行われます；プライベートIP（192.168.x、10.xなど）は常に自動的にプロキシを回避します",
    net_skip_tls: "TLS 検証をスキップ",
    net_skip_tls_desc: "自己署名証明書のメディアサーバー用 — 安全ではありません",
    net_redirect: "リダイレクト検出",
    net_redirect_hosts: "リダイレクトを調べるホスト",
    net_redirect_hosts_desc:
        "これらのホストのストリーム URL は、プレーヤーに渡す前に 30x リダイレクトを調べます（既定では空）",

    // System
    page_system: "システム",
    sys_appearance: "外観",
    sys_theme: "テーマ",
    sys_theme_desc: "ライト、ダーク、またはシステムに従う",
    sys_lang: "言語",
    sys_lang_desc: "UI の表示言語",
    sys_theme_system: "システム",
    sys_theme_light: "ライト",
    sys_theme_dark: "ダーク",
    sys_lang_system: "システム",
    sys_display: "表示",
    sys_font_size: "フォントサイズ",
    sys_font_size_desc: "UI のテキストサイズを調整します",
    sys_zoom: "UI 倍率",
    sys_zoom_desc: "HiDPI / 高解像度の全体ズーム — 現在の DPR：{dpr}",
    sys_font: "UI フォント",
    sys_font_desc: "インターフェースのフォントを選択します",
    sys_font_default: "既定（system-ui）",
    sys_startup: "起動",
    sys_autostart: "ログイン時に起動",
    sys_autostart_desc: "ログイン後に自動でアプリを起動します",
    sys_silent_start: "サイレント起動",
    sys_silent_start_desc:
        "ログイン自動起動時のみトレイに隠して起動します。手動起動時は常にメインウィンドウを表示します",
    sys_service: "Local Service",
    sys_listen_port: "Listen Port",
    sys_listen_port_desc:
        "Port used by the browser userscript to reach the local service. Changing it restarts the service automatically and must match the userscript port.",
    sys_listen_port_invalid: "Port must be between 1 and 65535; corrected automatically",
    sys_logs_title: "ログ",
    sys_log_level: "ログレベル",
    sys_log_level_desc:
        "トラブルシューティング時はより詳細な出力のため Debug に設定します",
    sys_log_max_size: "最大ログサイズ（MB）",
    sys_log_max_size_desc:
        "現在のファイルがこのサイズを超えると新しいファイルへローテーションします（20〜200 MB）",
    sys_log_max_size_capped: "最大値の 200 MB に制限しました",
    sys_log_max_size_floored: "最小値の 20 MB に引き上げました",
    sys_log_max_files: "最大ログファイル数",
    sys_log_max_files_desc:
        "保持するローテーション済みログファイル数（1〜14）。最も古いものが削除されます",
    sys_log_max_files_capped: "最大の 14 ファイルに制限しました",
    sys_log_mask: "機微なトークンをマスク",
    sys_log_mask_desc: "ログ内の機微なテキストをプレースホルダーに置き換えます",
    sys_cache: "キャッシュ",
    sys_cache_size: "現在のキャッシュサイズ",
    sys_cache_size_desc: "ログやその他のランタイムキャッシュが使用するディスク容量",
    sys_cache_clear: "キャッシュをクリア",
    sys_cache_clear_desc: "ログファイルを空にしてディスク容量を解放します",
    cache_confirm_title: "キャッシュをクリア",
    cache_confirm_message:
        "キャッシュをクリアする前にサービスを停止する必要があります。停止しないと書き込み中のログが不整合になる場合があります。サービスが停止していることを確認して続行しますか？",
    cache_confirm_ok: "クリア",
    cache_confirm_cancel: "キャンセル",
    cache_stop_first: "キャッシュをクリアする前にサービスを停止してください",
    cache_cleared: "キャッシュをクリアし、{size} を解放しました",
    sys_general: "一般",
    sys_about: "情報",
    sys_about_desc: "バージョン情報とオープンソースクレジット",
    sys_download: "ダウンロード",
    sys_speed_limit: "速度制限（MiB/s）",
    sys_speed_limit_desc:
        "ダウンロードとプリロードキャッシュが使用する帯域を制限します（MiB/s）。0＝無制限",
    sys_download_note:
        "プリロードとダウンロードモードは、ここで切り替えるのではなく、ブラウザーのユーザースクリプトのコマンドで起動します。スクリプトの「再生しながらキャッシュ」がプリロード、「ダウンロードのみ」がダウンロードモードです。ダウンロードモードには、メディアサーバーのアカウントがリソースのダウンロードを許可している必要もあります",
    sys_trakt: "Trakt.tv スクロブル",
    sys_trakt_sync_note:
        "再生が終わると、視聴状況が自動で Trakt に同期されます。約 80% 以上に達するとエピソードを視聴済みにし、それ未満ならマークしません。同じシーズンの他のエピソードでメディアサーバー上ですでに視聴済みのものもマークされますが、既存のものは重複しません。80% 未満では再生位置が記憶され、後で続きから再生でき、次のエピソードが「視聴中」に表示されます。同じエピソードを見直すと再度記録されます。短い間隔を許可するかは下の「重複を許可」スイッチで制御します。",
    sys_trakt_enabled: "Trakt同期を有効化",
    sys_trakt_enabled_desc: "オフにすると、視聴データはTraktへ同期されません",
    sys_trakt_setup_copy_failed: "コピーに失敗しました。手動で選択してコピーしてください",
    sys_trakt_id: "クライアント ID",
    sys_trakt_id_desc:
        "任意：空欄なら Kiseki 内蔵ログインを使用します。自前の Trakt アプリを使う場合のみ入力してください",
    sys_trakt_id_placeholder: "任意：自前の Trakt アプリの Client ID",
    sys_trakt_secret: "クライアントシークレット",
    sys_trakt_secret_desc:
        "任意：自前の機密クライアント Trakt アプリを使う場合のみ入力。空欄ならキー不要のデバイスコード認証を使用します",
    sys_trakt_secret_placeholder: "任意：自前アプリの Client Secret",
    sys_trakt_host: "有効にするホスト",
    sys_trakt_host_desc:
        "カンマ区切りのホストキーワード、いずれかに一致すると同期を有効にします；空欄ではどのサーバーにも一致しません。",
    sys_trakt_host_placeholder: "例：localhost, 192.168., emby.example.com",
    sys_trakt_dup: "重複マークを許可",
    sys_trakt_dup_desc:
        "オンの場合、完了のたびに同じエピソード／映画を再マークします。オフの場合はスロットル付きの重複排除が適用され、下で設定したスロットル時間内に同じ項目を再度視聴し終えても 1 回だけマークされます（さかのぼってマークする以前のエピソードは常に重複排除されます）",
    sys_trakt_dup_throttle: "重複マークのスロットル（秒）",
    sys_trakt_dup_throttle_desc:
        "「重複マークを許可」がオフのとき有効：この秒数以内に同じ項目を再度視聴し終えても 1 回だけ記録します。最小 120 秒",
    sys_bangumi: "Bangumi.tv トラッキング",
    sys_bangumi_sync_note:
        "再生が終わると、視聴状況が自動で Bangumi に同期されます。≥ 80% に達すると現在のエピソードを視聴済みにし、それ未満ならマークしません。同じシーズンのメディアサーバー上ですでに視聴済みの他のエピソードも追加されますが、既存のものは重複しません。マークすべきものがない場合（< 80% かつ履歴なし）、実際の視聴時間が ≥ 20 秒のときのみ作品を「観てる」に設定し、それ以外はスキップして誤った追加を防ぎます。",
    sys_bangumi_enabled: "Bangumi同期を有効化",
    sys_bangumi_enabled_desc: "オフにすると、視聴データはBangumiへ同期されません",
    sys_bangumi_host: "有効にするホスト",
    sys_bangumi_host_desc:
        "カンマ区切りのホストキーワード、いずれかに一致すると同期を有効にします；空欄ではどのサーバーにも一致しません。",
    sys_bangumi_host_placeholder: "例：localhost, 192.168., emby.example.com",
    sys_bangumi_user: "ユーザー名 / UID",
    sys_bangumi_user_desc: "bgm.tv のユーザー名、または bgm.tv/user/123456 の数字",
    sys_bangumi_user_placeholder: "例：123456",
    sys_bangumi_token: "アクセストークン",
    sys_bangumi_token_desc:
        "next.bgm.tv/demo/access-token で生成します — 空で無効になります",
    sys_bangumi_token_placeholder: "空にすると Bangumi を無効にします",
    sys_bangumi_private: "非公開コレクション",
    sys_bangumi_private_desc: "新しく同期した項目を公開プロフィールから隠します",
    sys_bangumi_genres: "ジャンルフィルター",
    sys_bangumi_genres_desc:
        "シリーズのジャンルに照合する正規表現。一致するシリーズのみ同期します",
    sys_bangumi_genres_placeholder: "动画|anime",
    sys_bangumi_map: "ID マッピング",
    sys_bangumi_map_desc:
        "tmdb/imdb/tvdb の作品や映画を特定の Bangumi 作品に固定します。最優先で適用されます。三つのシーズン形式：シーズン全体（S4）、閉区間（S5E1~S5E50、エピソード 1–50 のみ）、開区間（S5E51++、エピソード 51 以降）。右側の E±N はローカルエピソード番号を Bangumi ソート番号にシフトします。例：tmdb:10000|type:tv|S4 -> bgm:20000|E+59；tmdb:10000|type:tv|S5E1~S5E50 -> bgm:20001；tmdb:10000|type:tv|S5E51++ -> bgm:20002；tmdb:10001|type:movie -> bgm:30000。type を省略するとシーズンから推測します（シーズンがあれば TV、なければ映画）",
    map_placeholder: "tmdb:10000|type:tv|S4 -> bgm:20000|E+59",
    map_check: "確認して追加",
    map_remove: "削除",
    map_copy: "コピー",
    map_group_add: "新規グループ",
    map_group_name_placeholder: "グループ名",
    map_group_add_confirm: "作成",
    map_group_delete: "グループを削除",
    map_group_delete_confirm: "グループ「{name}」とすべてのマッピングを削除しますか？",
    map_item_delete_title: "マッピングを削除",
    map_item_delete_confirm: "このエントリを削除しますか？\n{entry}",
    map_group_default_label: "デフォルト",
    map_export: "エクスポート",
    map_export_done: "マッピングをエクスポートしました",
    map_import: "インポート",
    map_import_prefer: "インポートを優先（ローカルの競合を上書き）",
    map_import_done: "インポート完了：{added} 件追加、{replaced} 件置換",
    map_import_url: "URLからインポート",
    map_import_url_placeholder: "https://example.com/bangumi_map.json",
    map_import_url_confirm: "インポート",
    cfg_backup_busy: "バックアップ中…",
    cfg_importing: "インポート中…",
    bgm_auto_mark_subject_watched: "自動的に視聴済みにする",
    bgm_auto_mark_subject_watched_desc:
        "本編の全話が視聴済みになると、作品全体を自動的に視聴済みにします",
    bgm_history_follow_media_server: "履歴をメディアサーバーに合わせる",
    bgm_history_follow_media_server_desc:
        "メディアサーバーの1シーズンが複数のBangumiコレクションに分かれている場合、サーバーが再生済みとする以前のコレクションもまとめて補完します。オフの場合は、視聴中のエピソードが属するコレクションのみを補完します。",
    bgm_mark_watching: "視聴中としてマーク",
    bgm_mark_watching_desc:
        "オン：部分的な視聴でも作品を視聴中としてマークします。オフ：エピソードを最後まで視聴した場合のみステータスが更新されます。",
    map_err_empty: "マッピングを入力してください",
    map_err_format: "形式が不正です — 「LHS -> RHS」の形式が必要です",
    map_err_provider: "不明なソースです。tmdb / imdb / tvdb のみ対応しています",
    map_err_provider_id: "ID が不正です（tmdb/tvdb は数値、imdb は tt で始まる）",
    map_err_type: "type は tv または movie である必要があります",
    map_err_season: "シーズンが不正です。S4 のような正の整数が必要です",
    map_err_ep_range:
        "エピソード範囲が不正です。S5E106~S5E157（閉区間）または S5E158++（開区間）を使用し、開始が終了を超えてはなりません",
    map_err_subject: "Bangumi の作品 ID が不正です。正の整数が必要です",
    map_err_offset: "エピソードオフセットが不正です。E+59 や E-3 のような整数が必要です",
    map_err_movie_season: "映画にシーズンやエピソードオフセットは指定できません",
    map_err_duplicate: "同じマッピングがすでに存在します",
    sync_refresh: "認証を更新",
    sync_refreshing: "更新中…",
    sync_authorize_opened: "認証ページを開きました — ブラウザーで完了してください",
    sync_auth_valid: "認証は有効です",
    sync_start_service_first: "先にサービスを開始してください",
    sync_refresh_confirm_title: "認証を更新",
    sync_refresh_confirm_message:
        "今すぐ認証を手動で更新しますか？現在のトークンが無効な場合、認証ページがブラウザーで開きます。",
    sync_refresh_confirm_ok: "更新",
    sync_test: "認証を確認",
    sync_test_desc: "現在の認証情報が有効か確認します",
    sync_testing: "確認中…",
    sync_test_ok: "認証は有効です",
    sync_test_fail:
        "認証に失敗しました — 設定が誤っているか、まだ認証されていない可能性があります。右上の「認証を更新」をクリックしてください。",
    sync_incomplete: "設定が不完全です — 確認する前に必須項目を入力してください",

    // Config tab (config file + backup / restore / reset / update)
    page_config: "設定ファイル",
    cfg_file_title: "設定ファイル",
    cfg_backup_title: "バックアップと復元",
    cfg_backup_now: "今すぐバックアップ",
    cfg_backup_now_desc: "現在の設定をタイムスタンプ付きの zip にバックアップします",
    cfg_backup_done: "設定をバックアップしました",
    cfg_backup_list: "バックアップ",
    cfg_backup_list_desc: "最大 5 件まで保持します — 現在 {count} 件",
    cfg_backup_empty: "まだバックアップはありません",
    cfg_view: "表示",
    cfg_restore: "復元",
    cfg_delete: "削除",
    cfg_import: "バックアップを取り込み",
    cfg_import_desc: "外部の zip ファイルから設定を取り込んで復元します",
    cfg_restore_done: "設定を復元しました",
    cfg_restore_confirm_title: "設定を復元",
    cfg_restore_confirm_message:
        "現在の設定をバックアップ「{name}」で上書きしますか？元に戻せません。",
    cfg_import_confirm_title: "設定を取り込んで復元",
    cfg_import_confirm_message:
        "このバックアップを取り込んで現在の設定を上書きしますか？元に戻せません。",
    cfg_delete_confirm_title: "バックアップを削除",
    cfg_delete_confirm_message: "バックアップ「{name}」を削除しますか？",
    cfg_reset_title: "リセット",
    cfg_reset: "既定値にリセット",
    cfg_reset_desc: "すべての設定を既定値に戻します",
    cfg_reset_done: "設定を既定値にリセットしました",
    cfg_reset_confirm_title: "設定をリセット",
    cfg_reset_confirm_message:
        "既定の設定にリセットしますか？現在の設定は上書きされ、元に戻せません。",
    cfg_update_title: "更新",
    cfg_update_auto: "更新を自動チェック",
    cfg_update_auto_desc:
        "起動時に GitHub で新しいリリースを確認し、概要にヒントを表示します",
    cfg_update_check: "今すぐ確認",
    cfg_update_check_desc: "今すぐ GitHub で新しいバージョンを確認します",
    cfg_update_checking: "確認中…",
    cfg_update_check_failed:
        "アップデートを確認できませんでした。しばらくしてからもう一度お試しください。",
    cfg_update_available: "新しいバージョン v{version} が見つかりました",
    cfg_update_latest: "最新バージョン v{version} を使用しています",
    cfg_update_current_ver: "現在のバージョン",
    cfg_update_latest_ver: "最新バージョン",
    cfg_update_up_to_date: "最新版です",
    cfg_update_install: "ダウンロードしてインストール",

    // Update banner (overview)
    ov_update_available: "新しいバージョン v{version} が利用可能です",
    ov_update_action: "アップデートをインストール",
    ov_update_dismiss: "このバージョンを無視",
    ov_update_downloading: "アップデートをダウンロード中…",
    ov_update_failed: "アップデート失敗",
    ov_update_rate_limited:
        "GitHub のリクエスト制限に達しました。しばらく待つか、ネットワークノードを切り替えて再試行してください。",
    ov_update_checksum_mismatch:
        "更新パッケージの整合性チェックに失敗しました（SHA-256 不一致）。インストールを中止しました。再試行してください。",
    ov_update_extracting: "アップデートを展開中…",
    ov_update_installing: "新しいバージョンをインストール中…",
    sys_privacy: "プライバシー",
    sys_no_progress: "リアルタイム進捗レポートを無効化",
    sys_no_progress_desc:
        "再生中は Emby/Jellyfin に進捗ハートビートを送信しません。終了時に完了しきい値未満なら最終位置を報告し、到達していれば視聴済みとして記録します",
    sys_brand_logo: "ブランド領域を表示",
    sys_brand_logo_desc:
        "オフにすると、トップバーの Kiseki アイコン横のブランド名テキストを隠します。アイコン自体はローカルサービスの切り替えボタンのままです",
    sys_brand_name: "ブランド名",
    sys_brand_name_desc: "空のままにすると内蔵の多言語ブランド名を自動的に使用します",
    sys_app_icon: "カスタムアイコン",
    sys_app_icon_desc:
        "ウィンドウ内のブランドアイコンに使う PNG 画像を選択してください。最小解像度は 512x512 です",
    sys_app_icon_choose: "画像を選択",
    sys_app_icon_reset: "リセット",
    sys_app_icon_saved: "アイコンを更新しました",
    sys_app_icon_reset_done: "既定のアイコンに戻しました",
    sys_app_icon_too_small: "画像の解像度が低すぎます（{size}）。512x512 以上が必要です",
    sys_app_icon_invalid: "有効な PNG 画像を選択してください",
    sys_ui_style: "ビジュアルスタイル",
    sys_ui_style_desc: "Kiseki ブランド標準スタイル（旧 12 テーマも引き続き選択可能）",
    sys_ui_style_classic: "Obsidian",
    sys_ui_style_charcoal: "Charcoal",
    sys_ui_style_slate: "Slate",
    sys_live_backdrop: "リアルタイム背景ぼかし",
    sys_live_backdrop_desc:
        "オフのときは静的なマテリアルでスクロールを安定させます。オンにするとウィンドウ背後の内容を実際にぼかすため、より高い性能が必要です",
    sys_material_blur: "背景ぼかし",
    sys_material_blur_desc:
        "マテリアルのぼかし半径を調整します。値が大きいほど下の内容が強くぼけます",
    sys_center_nav: "サイドバーを中央寄せ",
    sys_center_nav_desc: "サイドバーのタブをグループとして垂直方向に中央寄せします",

    // Log levels
    log_error: "Error — クラッシュのみ",
    log_warn: "Warn — 異常な状態",
    log_info: "Info — 既定、通常の動作",
    log_debug: "Debug — トラブルシューティング",
    log_trace: "Trace — 完全な詳細",

    // Logs page
    page_logs: "ログ",
    logs_app: "アプリログ",
    logs_mpv: "mpv ログ",
    logs_filter: "フィルター…",
    logs_clear: "クリア",
    logs_clear_confirm: "本当にクリア？",
    logs_clearing: "クリア中…",
    logs_bottom: "↓ 最下部",
    logs_empty: "ログ出力を待機中…",
    logs_no_mpv:
        "mpv ログが見つかりません — 「mpv ログを選択」をクリックして読み込みます",
    logs_lines: "行",
    logs_loading_older: "古いログを読み込み中…",
    logs_scroll_older: "上にスクロールして古いログを読み込みます",
    logs_open_folder: "ログフォルダーを開く",
    logs_pick_mpv: "mpv ログを選択",
    logs_reset_mpv: "既定に戻す",
    logs_reset_mpv_title: "ログフォルダー内の既定の mpv ログに切り替えます",
    logs_anon: "匿名",
    logs_anon_title:
        "デバイス ID、トークン、IP、ユーザー ID、URL ホスト、Bangumi / Trakt のユーザー名を表示上のみ隠します。スクリーンショット共有に便利です。ログファイルは変更されず、ファイルの墨消しは引き続き「機微なテキスト」スイッチに従います",

    // About modal
    about_thanks: "クレジット",
    about_thanks_desc: "尽きないインスピレーションに感謝",
    about_version_label: "バージョン",

    // Autostart toasts
    autostart_on: "ログイン時の起動を有効にしました",
    autostart_off: "ログイン時の起動を無効にしました",

    // Font size options
    font_12: "12px（コンパクト）",
    font_13: "13px（既定）",
    font_14: "14px（快適）",
    font_15: "15px（大）",
    font_16: "16px（特大）",

    // Download
    page_download: "ダウンロード",
    dl_folder: "ダウンロードフォルダ",
    dl_folder_desc: "空欄にするとシステムデフォルトを使用",
    dl_browse: "参照…",
    dl_placeholder: "",
    dl_path_error: "パスが存在しません。入力を確認してください",

    // Bangumi duplicate throttle
    sys_bangumi_dup: "重複マークを許可",
    sys_bangumi_dup_desc:
        "オンにすると、同じエピソード／映画を視聴完了するたびに再度マークします；オフにすると節流重複除去が有効になり、下記の節流時間内では同じ項目を一度だけマークします",
    sys_bangumi_dup_throttle: "重複マークの節流時間（秒）",
    sys_bangumi_dup_throttle_desc:
        "「重複マークを許可」がオフのときに適用：同じ項目を指定秒数内に複数回見ても一度だけ記録；最小 120 秒",

    // TMDB
    sys_tmdb: "TMDB 連携",
    sys_tmdb_key: "API キー",
    sys_tmdb_key_desc:
        "同期時にメディアサーバーに不足しているメタデータを取得するための TMDB API キー。",
    sys_tmdb_api_link: "ここで API キーを作成",
    sys_tmdb_key_placeholder: "",

    // ── Brand refresh (v7) ────────────────────────────────────────────────────
    nav_top_overview: "ホーム",
    nav_top_play: "再生",
    nav_top_sync: "同期",
    nav_top_logs: "ログ",
    nav_top_prefs: "設定",
    sub_player: "プレーヤー",
    sub_version_prefer: "バージョンと字幕",
    sub_bangumi: "Bangumi",
    sub_trakt: "Trakt",
    sub_logs_app: "Kiseki ログ",
    sub_logs_mpv: "mpv ログ",
    sub_prefs_system: "システム",
    sub_prefs_network: "ネットワークとダウンロード",
    sub_prefs_config: "設定ファイル",
    topbar_coachmark:
        "Kiseki アイコンを押すといつでもローカルサービスを起動・停止できます",
    topbar_coachmark_dismiss: "了解",
    sys_ui_style_kiseki: "Kiseki（標準）",
    sys_nav_style: "トップバーのナビゲーション",
    sys_nav_style_desc: "角丸カプセル、または枠なしの控えめなハイライト",
    sys_nav_style_boxed: "角丸カプセル",
    sys_nav_style_flat: "枠なし",
    sys_bg_atmos: "背景の雰囲気",
    sys_bg_atmos_desc: "すっきり / 四隅のごく淡いかすみ / 上部のぼかしミスト",
    sys_bg_atmos_none: "すっきり（標準）",
    sys_bg_atmos_corners: "四隅の淡いかすみ",
    sys_bg_atmos_mist: "上部のぼかしミスト",
    sys_motion_level: "アニメーション",
    sys_motion_level_desc:
        "ロゴの起動・停止アニメーション、ダイヤル、画面遷移を制御します（システムの視差効果を減らす設定に連動）",
    sys_motion_level_flow10: "標準",
    sys_motion_level_static: "視差効果を減らす（静止）",
    sys_pause_dial_on_blur: "非アクティブ時にダイヤルを一時停止",
    sys_pause_dial_on_blur_desc:
        "他のアプリに切り替えている間はホームのリング回転を停止して負荷を下げます（最小化時は常に停止）",
    sys_topbar_status: "トップバーにポートと稼働時間を表示",
    sys_topbar_status_desc:
        "Kiseki アイコンの横にアドレスと稼働時間を表示します。オフでもマウスを載せれば確認できます",
    sys_recent_history: "最近の同期履歴",
    sys_persist_recent_syncs: "最近の同期記録をこの端末に保存",
    sys_persist_recent_syncs_desc:
        "オフにするとローカルファイルを即座に削除し、新しい記録の書き込みも停止します",
    sys_recent_sync_limit: "保存件数の上限",
    sys_recent_sync_limit_desc: "標準 100 件。0 で無制限",
    sys_timeline_interaction: "タイムラインノードの操作",
    sys_timeline_node_action: "タイムラインノードのクリック動作",
    sys_timeline_node_action_desc:
        "既定では認証情報を保存せずメディアサーバーの項目ページを開きます。直接再生に切り替えると、以降のブラウザでの Emby / Jellyfin 再生時にセッション認証情報をローカルに安全に保存します",
    sys_timeline_action_open_web: "メディアページを開く",
    sys_timeline_action_direct_play: "プレーヤーを直接起動",
    sys_timeline_episode_target: "エピソードの再生対象",
    sys_timeline_episode_target_desc:
        "メディアサーバーのリアルタイムな視聴状態に厳密に従って再生対象エピソードと再開位置を決定します",
    sys_timeline_target_exact: "記録されたエピソードをそのまま再生",
    sys_timeline_target_next_unwatched: "同シーズンの次の未視聴エピソード",
    sys_clear_sessions: "保存済みメディアサーバーセッションを削除",
    sys_clear_sessions_desc:
        "現在この端末に {count} 件のメディアサーバーセッション認証情報が保存されています",
    sys_clear_sessions_empty:
        "現在この端末に保存されているメディアサーバーセッション認証情報は 0 件です",
    sys_clear_sessions_btn: "クリア",
    sys_clear_sessions_done:
        "保存済みのメディアサーバーセッション {count} 件を削除しました",
    sys_clear_sessions_failed: "保存済みメディアサーバーセッションの削除に失敗しました",
    sys_reopen_onboarding: "セットアップガイドを再表示",
    sys_reopen_onboarding_desc:
        "3 ステップの流れ（ローカルプレーヤー、ブラウザスクリプト、任意の同期）をもう一度確認できます",
    sys_reopen_onboarding_action: "開く",
    net_proxy_section: "プロキシ",
    net_download_section: "ダウンロードと先読み",
    ov_day_today: "今日",
    ov_day_yesterday: "昨日",
    ov_day_unknown: "不明な日付",
    ov_load_more: "さらに読み込む",
    ov_recent_sync_partial: "一部同期",
    ov_target_unmatched: "未一致 · マッピングを紐付け",
    ov_target_search: "検索",
    ov_target_backfill_items: "+{count} 件を補完",
    ov_diag_copy: "診断をコピー",
    ov_diag_copy_tip: "不具合報告用に匿名化した診断情報をコピー",
    ov_diag_copied: "診断情報をコピーしました",
    ov_diag_copy_failed: "診断情報のコピーに失敗しました",
    ov_empty_stopped_title: "ローカルサービス一時停止中",
    ov_empty_stopped_sub:
        "左上の Kiseki アイコンを押せば、いつでもローカルサービスを再起動できます。",
    ov_empty_waiting_title: "視聴の軌跡を待っています",
    ov_empty_waiting_sub:
        "Emby または Jellyfin のブラウザ再生を始めると、同期の軌跡がここに記録されます。",
    ov_home_facade_records_sub: "幕が下りた後も、この瞬間はここに。",
    ov_home_timeline_lift: "Timeline を見る",
    ov_home_curtain_pull: "ダイヤルを表示",
    ov_empty_ready_title: "ローカル待機中",
    ov_empty_ready_sub:
        "ブラウザで再生を押すと、そのままローカルプレーヤーを起動します。",
    ov_empty_ready_cta: "Bangumi / Trakt 自動同期を有効にする →",
    logs_diag_copy: "直近のエラー診断をコピー",
    logs_diag_copy_tip: "直近の Bangumi エラー記録の匿名化済み Markdown をコピー",
    logs_diag_copied: "診断情報をコピーしました",
    logs_diag_none: "コピーできる直近のエラー診断はありません",
    test_connection: "接続をテスト",
    sys_trakt_connection: "Trakt 接続",
    sys_trakt_connection_desc:
        "Kiseki 内蔵アプリでワンクリックにログイン。キーの入力は不要です",
    sys_trakt_credentials: "Trakt 認証情報",
    sys_trakt_custom_client_desc:
        "Trakt でご自身が登録したアプリの認証情報を使用しています",
    trakt_login: "Trakt にログイン",
    trakt_login_waiting: "ブラウザでの確認を待っています…",
    trakt_login_cancel: "キャンセル",
    trakt_login_code_hint: "自動入力されない場合のコード：{code}（クリックでコピー）",
    trakt_login_opened: "ブラウザで認証ページを開きました。確認してください",
    trakt_login_failed: "Trakt へのログインに失敗しました",
    trakt_code_copied: "認証コードをコピーしました",
    trakt_connected: "接続済み",
    trakt_connected_user: "接続済み · @{username}",
    trakt_reauth: "再ログイン",
    trakt_switch_builtin: "Kiseki 内蔵ログインを使う",
    trakt_switched_builtin: "Kiseki 内蔵ログインに切り替えました",
    trakt_custom_client_tag: "カスタム Client ID",
    trakt_advanced_title: "詳細：独自の Trakt API アプリを使う",
    trakt_advanced_desc: "trakt.tv でご自身が登録したアプリを使う場合のみ入力が必要です",
    trakt_invalid_client:
        "この Client ID は無効です。ワンクリックで Kiseki 内蔵ログインに切り替えられます。",
    trakt_invalid_client_custom:
        "この Client ID は無効です。「詳細設定」に入力した自前アプリの Client ID と Client Secret を確認してください。",
    trakt_no_client:
        "このビルドには Trakt Client ID が組み込まれていません。ご自身の Client ID を入力してください。",
    trakt_attribution: "Kiseki uses Trakt but is not endorsed or certified by Trakt.",
    trakt_status_expired: "コードの有効期限が切れました。もう一度ログインしてください",
    trakt_status_denied: "ブラウザで認可が拒否されました",
    trakt_status_error: "認可処理でエラーが発生しました",
    onboarding_title: "Kiseki をはじめる",
    onboarding_sub:
        "重要な設定は 3 ステップで完了します。あとから「設定」でいつでも変更できます",
    onboarding_step_player: "ローカルプレーヤー",
    onboarding_step_userscript: "ブラウザスクリプト",
    onboarding_step_sync: "任意の同期",
    onboarding_next: "次へ",
    onboarding_back: "戻る",
    onboarding_skip: "スキップ",
    onboarding_finish: "完了して Kiseki に入る",
    onboarding_player_title: "ローカルプレーヤーを選択",
    onboarding_player_desc:
        "次のプレーヤーが自動検出されました。クリックするだけで設定できます。実行ファイルを手動で選ぶこともできます。",
    onboarding_player_detecting: "ローカルプレーヤーを検出しています…",
    onboarding_player_none:
        "プレーヤーが自動検出されませんでした。実行ファイルを手動で選択してください。",
    onboarding_player_recommended: "おすすめ",
    onboarding_player_browse: "実行ファイルを手動で選択",
    onboarding_player_selected: "選択済み：{path}",
    onboarding_player_saved: "プレーヤー設定を保存しました",
    onboarding_userscript_title: "ブラウザ拡張スクリプトをインストール",
    onboarding_userscript_desc:
        "Emby や Jellyfin で再生を押すと、スクリプトがローカルプレーヤーへ引き渡し、Kiseki がバックグラウンドで同期します。",
    onboarding_userscript_greasy: "Greasy Fork ページを開く",
    onboarding_userscript_direct: "kiseki.user.js を直接インストール",
    onboarding_userscript_ext:
        "Tampermonkey や Violentmonkey などのユーザースクリプト管理拡張が必要です。",
    onboarding_userscript_migrate:
        "旧版の etlp スクリプトを導入済みの場合は、重複起動を防ぐため kiseki.user.js に切り替えて旧スクリプトを無効化してください。",
    onboarding_sync_title: "任意の同期サービス",
    onboarding_sync_desc:
        "ブラウザ再生をローカルプレーヤーへ渡すだけでも十分です。視聴記録を自動で残したいときだけ接続してください。",
    onboarding_sync_bangumi: "Bangumi 同期を設定",
    onboarding_sync_trakt: "Trakt にログイン",
    onboarding_sync_trakt_waiting: "ブラウザでの確認を待っています…",
    onboarding_sync_trakt_connected: "Trakt に接続しました",
    onboarding_sync_trakt_code:
        "自動入力されない場合のコード：{code}（クリックでコピー）",
    onboarding_sync_cancel: "キャンセル",
    onboarding_sync_skip_note:
        "スキップして、あとから「同期」で有効にすることもできます。",

    // Settings polish
    field_show: "表示",
    field_hide: "非表示",
    close_label: "閉じる",
    tag_expand_more: "+{count} ▾",
    tag_collapse: "閉じる ▴",
    bgm_test_short: "テスト",
    bgm_group_sync: "マッチングと同期",
    bgm_group_mapping: "カスタム件名マッピング",
    bgm_group_advanced: "詳細設定",
    trakt_not_connected_title: "Trakt アカウント未接続",
    trakt_not_connected_desc: "ログインすると視聴履歴が自動で同期されます",

    // Phase 10 visual polish & modernized settings
    sys_accent_color: "アクセントカラー",
    sys_accent_color_desc:
        "既定はモノクロ。パレットやカラーピッカーから自由に差し色を選べます",
    accent_mono: "モノクロ（既定）",
    accent_lavender: "ラベンダー",
    accent_rose: "ローズ",
    accent_cobalt: "コバルト",
    accent_amber: "アンバー",
    accent_teal: "ティール",
    accent_coral: "コーラル",
    accent_custom: "カスタムカラー",
    sync_host_scope: "対象サーバー",
    sync_host_scope_desc:
        "既定ではすべての Emby / Jellyfin サーバーに適用、または指定ドメインに限定",
    sync_host_scope_all: "すべてのサーバー",
    sync_host_scope_custom: "指定ドメイン",
    vp_filter_empty: "未設定",
    vp_filter_edit: "編集を開く",
    unit_eps: "話",
    unit_items: "件",
    unit_files: "件",
    trakt_limit_hint:
        "Trakt で連携アプリ上限に達した場合は、Trakt の Connected Apps から不要な連携を解除してやり直してください。",
    onboarding_bgm_configured: "設定済み",
    onboarding_bgm_collapse: "閉じる",
    onboarding_bgm_edit: "設定を変更",
    onboarding_bgm_get_token: "アクセストークンを取得 ↗",
    onboarding_bgm_save: "保存して有効化",
    onboarding_bgm_saved: "Bangumi 同期を保存して有効化しました",
    onboarding_bgm_token_required: "先に Bangumi アクセストークンを入力してください",
    ov_addr_copied: "{addr} をコピーしました",
    ov_copy_addr_tip: "クリックして {addr} をコピー",
    ov_dial_start_tip: "クリックしてローカルサービスを起動",
    ov_dial_stop_tip: "クリックしてローカルサービスを停止",
    ov_node_open_tip: "{server} を開く",
    ov_node_direct_play_tip: "クリックして直接再生",
    ov_node_direct_play_tip_with_web:
        "クリックして直接再生 · Ctrl+クリックまたは中クリックでページを開く",
    ov_node_open_web_btn: "{server} で項目ページを開く",
    ov_replay_starting: "プレーヤーを起動中：{title}",
    ov_replay_err_401_opened:
        "メディアサーバーのログイン有効期限が切れました。ローカルセッションを削除し、項目ページを開きました。",
    ov_replay_err_401:
        "メディアサーバーのログイン有効期限が切れました。ローカルセッションを削除しました。",
    ov_replay_err_403_opened:
        "メディアサーバーへのアクセスが拒否されました（同時再生数・権限・ポリシー制限）。確認のためページを開きました。",
    ov_replay_err_403:
        "メディアサーバーへのアクセスが拒否されました（同時再生数・権限・ポリシー制限）。",
    ov_replay_err_player_missing:
        "設定されたローカルプレーヤーが見つかりません。設定でプレーヤーのパスを確認してください。",
    ov_replay_err_offline:
        "ローカルサービスが停止しています。直接再生の前にサービスを起動してください。",
    ov_replay_err_404: "メディアサーバー上に項目が見つかりません（404）。",
    ov_replay_err_no_sources:
        "メディアサーバーから再生可能なソースが返されませんでした。",
    ov_replay_err_redirect: "ストリームのリダイレクト URL の解決に失敗しました。",
    ov_replay_err_429:
        "メディアサーバーのリクエスト制限に達しました（429）。しばらくしてから再試行してください。",
    ov_replay_err_5xx:
        "メディアサーバーでエラーが発生しました（5xx）。しばらくしてから再試行してください。",
    ov_replay_err_timeout:
        "メディアサーバーへの接続がタイムアウトしました（10 秒）。ネットワークを確認して再試行してください。",
    ov_replay_err_network:
        "メディアサーバーに接続できません。ネットワークとサーバーの状態を確認してください。",
    ov_pb_failed_toast: "プレーヤーの起動に失敗しました：{title}",
    ov_unmatched_short: "未一致",
    ov_search_in_bgm: "Bangumi で「{title}」を検索",
    logs_latest: "↓ 最新",

    // Navigation shell, timeline polish & appearance options
    sys_nav_layout: "ナビゲーションの配置",
    sys_nav_layout_desc:
        "既定ではトップバーを使用し、折りたたみ可能なサイドバーに切り替えられます",
    sys_nav_layout_topbar: "トップバー",
    sys_nav_layout_console: "サイドバー",
    sys_platform_columns: "プラットフォーム列",
    sys_platform_columns_desc:
        "既定ではコンパクトなインライン配置、または Bangumi / Trakt で揃えた固定 2 列",
    sys_platform_columns_compact: "コンパクト",
    sys_platform_columns_equal: "等幅 2 列",
    sys_air_depth: "空気の奥行き",
    sys_air_depth_desc: "ニュートラルな上部のハイライトとごく淡い下部の雰囲気",
    side_collapse: "サイドバーを折りたたむ",
    side_expand: "サイドバーを展開",
    ov_day_meta: "{date} · {count} 件",
    ov_day_count: "{count} 件",
    ov_day_fail_count: "{count} 件失敗",
    ov_day_fail_jump_tip: "今日の失敗レコードへジャンプ",
    ov_today_digest: "今日",
    ov_today_tick_failed: "同期に失敗",
    ov_recent_sync_extra_items: "{count} 件を補完",

    // Settings IA, unified proxy, onboarding residency & sync coachmark
    sub_prefs_appearance: "外観",
    sub_sync_records: "履歴と通知",
    sub_logs_settings: "ログ設定",
    pl_playlist: "プレイリスト",
    app_group_theme: "テーマと配色",
    app_group_layout: "ナビゲーションとレイアウト",
    app_group_display: "表示とタイポグラフィ",
    app_group_motion: "雰囲気とモーション",
    net_proxy_address: "プロキシアドレス",
    net_proxy_address_desc:
        "HTTP/HTTPS リクエストと mpv に適用されます。http://、https://、または host:port（既定 http://）に対応（SOCKS5 非対応）。空欄で無効",
    net_proxy_err_scheme:
        "{scheme}:// プロキシは非対応です。http:// または https:// を使用してください",
    net_proxy_err_invalid:
        "プロキシアドレスが無効です（例: 127.0.0.1:7890 または http://127.0.0.1:7890）",
    net_proxy_https_notice:
        "https:// はプロキシサーバー自体への TLS 接続を意味します（ローカルプロキシは通常 http://）。mpv の https:// プロキシ対応は限定的です",
    net_proxy_legacy_split_notice:
        "従来の HTTP/HTTPS 個別プロキシ設定が有効です。Enter または「統一して保存」で統合できます",
    net_proxy_unify_save: "統一して保存",
    sys_silent_start_disabled_desc:
        "先に自動起動を有効にしてください。サイレント起動は自動起動時のみ有効で、手動起動時はメインウィンドウが表示されます",
    onboarding_residency_title: "バックグラウンド常駐",
    onboarding_residency_desc:
        "ウィンドウを閉じるとトレイに格納され、バックグラウンド同期を継続します。",
    onboarding_sync_notify_note:
        "同期通知は既定で失敗時のみ表示されます。「同期 › 履歴と通知」で変更できます。",
    sync_coachmark_body:
        "同期通知は既定で失敗時のみ表示されます。「同期 › 履歴と通知」で変更できます。",
    sync_coachmark_action: "設定を見る",
    sync_coachmark_dismiss: "了解",
};
