import { zhCN } from "./zh-CN";

export const sr: typeof zhCN = {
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
    onboarding_bgm_user_required: "Please enter a Bangumi username / UID first",
    onboarding_bgm_token_invalid:
        "Bangumi access token validation failed — please check and try again",
    onboarding_bgm_user_mismatch:
        "The access token is valid, but the username / UID does not match the account that owns it",
    ov_addr_copy_failed: "Failed to copy local address",
    vp_filter_checking: "Checking…",
    ov_recent_sync: "Nedavna sinhronizacija",
    ov_recent_sync_clear: "Očisti",
    ov_recent_sync_clear_failed: "Failed to clear recent sync history",
    ov_recent_sync_empty: "Nema nedavne aktivnosti sinhronizacije",
    ov_recent_sync_completed: "Sinhronizacija gledanja",
    ov_recent_sync_backfill: "Dopuna istorije",
    ov_recent_sync_already: "Već odgledano",
    ov_recent_sync_failed: "Greška sinhronizacije",
    ov_recent_sync_open_mapping_tip: "Otvori mapiranje Bangumi ID-a da dodaš pravilo",
    ov_recent_sync_multi_bgm: "{count} Bangumi stavki",
    ov_recent_sync_movie: "Film",
    ov_recent_sync_backfill_eps: "Допуњено {range}",
    ov_recent_sync_plus_eps: "Допуњено {count} ep.",
    sys_notifications: "Obaveštenja",
    sys_sync_notify_mode: "Obaveštenja o rezultatu sinhronizacije",
    sys_sync_notify_mode_desc:
        "Kontroliše da li se prikazuju desktop obaveštenja za rezultate sinhronizacije Bangumi / Trakt (agregirano u najviše jedan iskačući prozor po sesiji)",
    sys_sync_notify_off: "Isključeno",
    sys_sync_notify_failure_only: "Samo greške",
    sys_sync_notify_all: "Svi rezultati",

    // App
    app_name: "Kiseki",

    // Common
    add: "Додај",
    add_placeholder: "Унесите и притисните Enter за додавање",
    open_dir: "Отвори директоријум",
    loading: "Учитавање конфигурације…",

    // Overview
    page_overview: "Преглед",
    ov_service: "Локални сервис",
    ov_running: "Покренут",
    ov_stopped: "Заустављен",
    ov_port: "Порт",
    ov_port_desc: "Локална адреса за слушање",
    ov_uptime: "Време рада",
    ov_uptime_desc: "Од покретања сервиса",
    ov_address: "Адреса",
    ov_address_desc: "Само localhost",
    ov_config: "Подешавање",
    ov_config_file: "Конфигурациони фајл",
    ov_config_file_desc: "Прегледај или отвори у спољном едитору",
    ov_edit_config: "Уреди конфигурацију",
    ov_restart: "Поново покрени сервис",
    ov_restart_desc:
        "Заустави сервис, ослободи ресурсе и поново покрени са најновијом конфигурацијом",
    ov_about: "О програму",
    ov_about_desc: "Информације о верзији и захвалнице за отворени код",
    ov_view: "Прикажи",
    ov_start: "Покрени",
    ov_stop: "Заустави",

    // Toasts
    toast_started: "Сервис покренут на порту {port}",
    toast_stopped: "Сервис заустављен",
    toast_restarted: "Сервис поново покренут на порту {port}",
    toast_start_failed: "Покретање сервиса није успело",
    toast_stop_failed: "Заустављање сервиса није успело",
    toast_restart_failed: "Поновно покретање сервиса није успело",
    toast_open_failed: "Отварање није успело",
    sync_not_configured: "Још није подешено — прво попуните поља",

    // Player
    page_player: "Плејер",
    pl_type: "Тип плејера",
    pl_type_desc: "Изаберите локални медија плејер",
    pl_startup: "Опције покретања",
    pl_fullscreen: "Пун екран",
    pl_fullscreen_desc: "Покрени плејер у режиму пуног екрана",
    pl_mute: "Покрени без звука",
    pl_mute_desc: "Покрени са утишаним звуком (mpv --mute=yes)",
    pl_pretty_title: "Леп наслов",
    pl_pretty_title_desc: "Додај назив сервера на почетак наслова прозора плејера",
    pl_kill_start: "Заустави при покретању",
    pl_kill_start_desc: "Заустави постојеће процесе плејера при покретању",
    pl_path: "Путања плејера",
    pl_path_desc:
        "Опционо; ако је унето, ова путања има предност при покретању, иначе се изабрани плејер тражи у PATH-у",
    pl_browse: "Прегледај…",
    pl_path_error: "Путања није пронађена — проверите унос",
    pl_path_conflict:
        "Ова путања одговара плејеру {detected}, што се разликује од изабраног {selected}; путања и даље има предност — проверите тип или обришите путању",
    pl_path_unrecognized:
        "Име фајла није препознато као познат плејер; ова путања ће се покренути са аргументима за {selected}",
    pl_progress_support:
        "Извештавање о напретку: mpv / IINA су потпуно подржани — ажурирања у реалном времену током репродукције, бележење позиције за наставак при изласку, означавање као одгледано, синхронизација са Trakt / Bangumi и праћење по епизодама. Остали плејери бележе само финалну позицију и синхронизују при изласку, без извештавања у реалном времену; VLC репродукује цео сезон, MPC и dandanplay — за једну епизоду, а читање позиције у PotPlayer-у ради само на Windows-у",

    // Version prefer
    page_vp: "Предност верзије",
    vp_priority: "Редослед приоритета верзија",
    vp_keywords: "Ознаке верзије",
    vp_keywords_desc:
        "Када за исту епизоду постоји више датотека, бира се она чија путања одговара ознаци највише у листи. Пример: «TeamX → GroupA → StreamB» — ако су доступне све три верзије, бира се TeamX; ако не — GroupA; итако даље",
    vp_keywords_placeholder: "нпр. TeamX, GroupA, StreamB",
    vp_playlist: "Стратегија верзија листе",
    vp_playlist_desc:
        "Контролише како остале епизоде сезоне у листи за репродукцију бирају верзију (тренутно пуштена епизода остаје непромењена)",
    vp_playlist_follow_only: "Само прати тренутну",
    vp_playlist_follow_with_prefer: "Прати + приоритет",
    vp_playlist_prefer_only: "Само по приоритету",
    vp_playlist_prefer_only_empty_hint:
        "Још нема активних ознака верзије — привремено се прати тренутна верзија док не додате кључну реч.",
    vp_subtitle: "Предност титлова",
    vp_sub_priority: "Приоритет титлова",
    vp_sub_priority_desc: "Упоредите кључне речи стаза титлова по редоследу",
    vp_sub_priority_placeholder: "нпр. Simplified, CHS",
    vp_sub_extract: "Извлачење титлова из других верзија",
    vp_sub_extract_desc: "Извлачи титлове из других верзија кад у тренутној нема",
    vp_sub_extract_placeholder: "нпр. CHS, Simplified",
    vp_limits: "Ограничења листе за репродукцију",
    vp_max_eps: "Макс. епизода по сесији",
    vp_max_eps_desc:
        "Епизоде се сечу кад се достигне овај лимит; 0 или празно значи без ограничења (препорука: 10–100)",
    vp_filter: "Отисак верзије",
    vp_filter_desc:
        "Извлачи карактеристике верзије из путање тренутно пуштане датотеке као «отисак». У листу репродукције додају се само епизоде чије путање садрже потпуно исти скуп карактеристика, закључавајући целу сезону на исту верзију. Пример: ако regex одговара «TeamX» и «1080p» у тренутној датотеци, укључују се само епизоде које садрже обе речи (празно = искључено)",
    vp_filter_placeholder: "нпр. |TeamX|1080p|CHS",
    vp_filter_valid: "Важећи регуларни израз",
    vp_filter_invalid: "Неважећи регуларни израз",

    // Network
    page_network: "Мрежа",
    net_proxy_http: "HTTP прокси",
    net_proxy_https: "HTTPS прокси",
    net_proxy_socks5: "SOCKS5 прокси",
    net_proxy_desc:
        "Само host:port; налепите пун URL за аутоматско откривање схеме; оставите празно за онемогућавање",
    net_proxy_https_desc:
        "Користи се за шифроване (HTTPS) везе; ако је празно, враћа се на HTTP прокси; исти формат као HTTP",
    net_proxy_socks5_desc:
        "Проксира сав протоколни саобраћај; идеално за мреже без HTTP тунела; оставите празно за онемогућавање",
    net_proxy_enabled: "Омогући прокси",
    net_proxy_enabled_desc:
        "Када је искључено, URL се чува али су све конекције директне; приватне IP адресе (192.168.x, 10.x) увек аутоматски заобилазе прокси",
    net_skip_tls: "Прескочи TLS верификацију",
    net_skip_tls_desc: "За медијске сервере са самопотписаним сертификатима — небезбедно",
    net_redirect: "Откривање преусмеравања",
    net_redirect_hosts: "Хостови за проверу преусмеравања",
    net_redirect_hosts_desc:
        "URL-ови стримова ових хостова проверавају се на 30x преусмеравање пре него што се пошаљу плејеру (подразумевано празно)",

    // System
    page_system: "Систем",
    sys_appearance: "Изглед",
    sys_theme: "Тема",
    sys_theme_desc: "Светла, тамна или по систему",
    sys_lang: "Језик",
    sys_lang_desc: "Језик интерфејса",
    sys_theme_system: "Системска",
    sys_theme_light: "Светла",
    sys_theme_dark: "Тамна",
    sys_lang_system: "Системски",
    sys_display: "Екран",
    sys_font_size: "Величина фонта",
    sys_font_size_desc: "Подеси величину текста интерфејса",
    sys_zoom: "Зум интерфејса",
    sys_zoom_desc: "Опште скалирање за HiDPI / висока резолуција — тренутни DPR: {dpr}",
    sys_font: "Фонт интерфејса",
    sys_font_desc: "Изаберите фонт интерфејса",
    sys_font_default: "Подразумевани (system-ui)",
    sys_startup: "Покретање",
    sys_autostart: "Покрени при пријави",
    sys_autostart_desc: "Аутоматски покрени апликацију при пријави на систем",
    sys_silent_start: "Тихо покретање",
    sys_silent_start_desc:
        "Покрени скривено у треју само при аутопокретању; ручно покретање увек приказује главни прозор",
    sys_service: "Local Service",
    sys_listen_port: "Listen Port",
    sys_listen_port_desc:
        "Port used by the browser userscript to reach the local service. Changing it restarts the service automatically and must match the userscript port.",
    sys_listen_port_invalid: "Port must be between 1 and 65535; corrected automatically",
    sys_logs_title: "Логови",
    sys_log_level: "Ниво лога",
    sys_log_level_desc: "Поставите Debug за детаљнији испис при отклањању грешака",
    sys_log_max_size: "Макс. величина лога (МБ)",
    sys_log_max_size_desc:
        "Прелазак на нови фајл кад тренутни прекорачи ову величину (20–200 МБ)",
    sys_log_max_size_capped: "Ограничено на максимум од 200 МБ",
    sys_log_max_size_floored: "Повећано на минимум од 20 МБ",
    sys_log_max_files: "Макс. фајлова лога",
    sys_log_max_files_desc:
        "Број ротираних фајлова лога за чување (1–14); најстарији се брише",
    sys_log_max_files_capped: "Ограничено на максимум од 14 фајлова",
    sys_log_mask: "Маскирај осетљиве токене",
    sys_log_mask_desc: "Замени осетљиви текст у логовима заменским знаковима",
    sys_cache: "Кеш",
    sys_cache_size: "Тренутна величина кеша",
    sys_cache_size_desc:
        "Простор на диску који користе логови и остали кеш за извршавање",
    sys_cache_clear: "Очисти кеш",
    sys_cache_clear_desc: "Испразни фајлове лога ради ослобађања простора на диску",
    cache_confirm_title: "Очисти кеш",
    cache_confirm_message:
        "Сервис мора бити заустављен пре чишћења кеша, иначе логови који се пишу могу постати неконзистентни. Потврђујете да је сервис заустављен и желите да наставите?",
    cache_confirm_ok: "Очисти",
    cache_confirm_cancel: "Откажи",
    cache_stop_first: "Зауставите сервис пре чишћења кеша",
    cache_cleared: "Кеш очишћен, ослобођено {size}",
    sys_general: "Опште",
    sys_about: "О програму",
    sys_about_desc: "Информације о верзији и захвалнице за отворени код",
    sys_download: "Преузимање",
    sys_speed_limit: "Ограничење брзине (МиБ/с)",
    sys_speed_limit_desc:
        "Ограничава пропусни опсег преузимања и предкеширања (МиБ/с); 0 = без ограничења",
    sys_download_note:
        "Предкеширање и режим преузимања покрећу се командама корисничке скрипте прегледача, а не овде: 'кешируј током репродукције' у скрипти је предкеширање, а 'само преузми' је режим преузимања; режим преузимања захтева да ваш налог медија сервера дозвољава преузимање средстава",
    sys_trakt: "Trakt.tv скробловање",
    sys_trakt_sync_note:
        "Кад се репродукција заврши, ваше гледање се аутоматски синхронизује са Trakt-ом: достизање приближно 80 % или више означава епизоду као одгледану, мање остаје необележено; остале епизоде истог сезона које сте завршили на медија серверу такође се означавају, без дупликата постојећих. Испод 80 % ваша позиција се памти за наставак касније, а следећа епизода се појављује у 'Nastavi gledanje'; поновна репродукција исте епизоде бележи је поново — да ли је кратак интервал дозвољен контролише прекидач 'дозволи дупликате' испод.",
    sys_trakt_enabled: "Укључи Trakt синхронизацију",
    sys_trakt_enabled_desc:
        "Када је искључено, подаци о гледању се не синхронизују са Trakt",
    sys_trakt_setup_copy_failed: "Копирање није успело — означите и копирајте ручно",
    sys_trakt_id: "Client ID",
    sys_trakt_id_desc:
        "Opcionalno: ostavite prazno za ugrađenu Kiseki prijavu; popunite samo ako koristite sopstvenu Trakt aplikaciju",
    sys_trakt_id_placeholder: "Opcionalno: Client ID sopstvene Trakt aplikacije",
    sys_trakt_secret: "Client Secret",
    sys_trakt_secret_desc:
        "Opcionalno: samo za sopstvenu poverljivu Trakt aplikaciju; ostavite prazno za prijavu kodom uređaja bez ključa",
    sys_trakt_secret_placeholder: "Opcionalno: Client Secret sopstvene aplikacije",
    sys_trakt_host: "Укључи хост",
    sys_trakt_host_desc:
        "Кључне речи хоста раздвојене зарезом, оставите празно за онемогућавање；нпр. emby.local, 192.168.1",
    sys_trakt_host_placeholder: "нпр. localhost, 192.168., emby.example.com",
    sys_trakt_dup: "Дозволи поновно означавање",
    sys_trakt_dup_desc:
        "Кад је укључено, свако завршавање поново означава исту епизоду/филм; кад је искључено, примењује се дедупликација са ограничењем: исти ставку завршена поново у оквиру прозора ограничења испод бележи се само једном (ранији backfill епизоди увек се дедуплицирају)",
    sys_trakt_dup_throttle: "Ограничење поновног означавања (секунде)",
    sys_trakt_dup_throttle_desc:
        "Активно кад је 'Дозволи поновно означавање' искључено: исти ставку завршена поново у оквиру овог броја секунди бележи се само једном. Минимум 120 с",
    sys_bangumi: "Bangumi.tv праћење",
    sys_bangumi_sync_note:
        "Кад се репродукција заврши, ваше гледање се аутоматски синхронизује са Bangumi: достизање ≥ 80 % означава тренутну епизоду као одгледану, мање остаје необележено; остале епизоде истог сезона завршене на медија серверу такође се додају без дупликата. Ако нема шта да се означи (< 80 % и без историје), дело се поставља у стање 'гледам' само ако је ефективно трајање гледања ≥ 20 секунди, иначе се прескаче да би се избегло случајно додавање.",
    sys_bangumi_enabled: "Укључи Bangumi синхронизацију",
    sys_bangumi_enabled_desc:
        "Када је искључено, подаци о гледању се не синхронизују са Bangumi",
    sys_bangumi_host: "Укључи хост",
    sys_bangumi_host_desc:
        "Кључне речи хоста раздвојене зарезом, оставите празно за онемогућавање；нпр. emby.local, 192.168.1",
    sys_bangumi_host_placeholder: "нпр. localhost, 192.168., emby.example.com",
    sys_bangumi_user: "Корисничко ime / UID",
    sys_bangumi_user_desc: "Корисничко ime bgm.tv или бројеви у bgm.tv/user/123456",
    sys_bangumi_user_placeholder: "нпр. 123456",
    sys_bangumi_token: "Приступни токен",
    sys_bangumi_token_desc:
        "Генерисан на next.bgm.tv/demo/access-token — оставите празно за онемогућавање",
    sys_bangumi_token_placeholder: "Оставите празно за онемогућавање Bangumi",
    sys_bangumi_private: "Приватна колекција",
    sys_bangumi_private_desc: "Сакриј новосинхронизоване уносе са вашег јавног профила",
    sys_bangumi_genres: "Филтер жанрова",
    sys_bangumi_genres_desc:
        "Регуларни израз упарен са жанровима серијала; синхронизују се само одговарајући серијали",
    sys_bangumi_genres_placeholder: "动画|anime",
    sys_bangumi_map: "Мапирање ID-јева",
    sys_bangumi_map_desc:
        "Закачи серијал или филм tmdb/imdb/tvdb за тачан Bangumi субјекат; има највиши приоритет. Три формата сезоне: цела сезона (S4), затворен опсег епизода (S5E1~S5E50, само епизоде 1–50), отворен опсег (S5E51++, од епизоде 51 надаље). E±N с десне стране помера локални индекс епизоде на редни број Bangumi. Примери: tmdb:10000|type:tv|S4 -> bgm:20000|E+59; tmdb:10000|type:tv|S5E1~S5E50 -> bgm:20001; tmdb:10000|type:tv|S5E51++ -> bgm:20002; tmdb:10001|type:movie -> bgm:30000. Без type закључује се из сезоне (присуство сезоне значи TV, иначе филм)",
    map_placeholder: "tmdb:10000|type:tv|S4 -> bgm:20000|E+59",
    map_check: "Провери и додај",
    map_remove: "Уклони",
    map_copy: "Копирај",
    map_group_add: "Нова група",
    map_group_name_placeholder: "Назив групе",
    map_group_add_confirm: "Креирај",
    map_group_delete: "Уклони групу",
    map_group_delete_confirm: 'Уклонити групу „{name}" и све њене уносе?',
    map_item_delete_title: "Уклони везу",
    map_item_delete_confirm: "Уклонити овај унос?\n{entry}",
    map_group_default_label: "Подразумевано",
    map_export: "Извези",
    map_export_done: "Мапирања извезена",
    map_import: "Увези",
    map_import_prefer: "Предност увоза (преписи локалне конфликте)",
    map_import_done: "Увоз завршен: додато {added}, замењено {replaced}",
    map_import_url: "Увези са URL",
    map_import_url_placeholder: "https://example.com/bangumi_map.json",
    map_import_url_confirm: "Увези",
    cfg_backup_busy: "Прављење резервне копије…",
    cfg_importing: "Увожење…",
    bgm_auto_mark_subject_watched: "Аутоматски означи као одгледано",
    bgm_auto_mark_subject_watched_desc:
        "Аутоматски означава цео унос као одгледан када су све његове главне епизоде означене као одгледане",
    bgm_history_follow_media_server: "Историја прати медијски сервер",
    bgm_history_follow_media_server_desc:
        "Када сезона медијског сервера одговара већем броју Bangumi колекција, допуњавају се и раније колекције које сервер означава као одгледане. Када је искључено, допуњава се само колекција епизоде коју гледате.",
    bgm_mark_watching: "Означи као у гледању",
    bgm_mark_watching_desc:
        "Укључено: делимично гледање означава дело као у гледању. Искључено: статус се ажурира само после потпуно одгледане епизоде.",
    map_err_empty: "Унесите мапирање",
    map_err_format: "Погрешан формат — очекује се 'LHS -> RHS'",
    map_err_provider: "Непознати провајдер; подржани су само tmdb / imdb / tvdb",
    map_err_provider_id: "Погрешан ID (tmdb/tvdb нумерички, imdb почиње са tt)",
    map_err_type: "type мора бити tv или movie",
    map_err_season: "Погрешна сезона; очекује се позитиван цео број, нпр. S4",
    map_err_ep_range:
        "Погрешан опсег епизода; користите S5E106~S5E157 (затворен) или S5E158++ (отворен); почетак не може бити већи од краја",
    map_err_subject: "Погрешан ID Bangumi субјекта; очекује се позитиван цео број",
    map_err_offset: "Погрешан помак епизода; очекује се цео број, нпр. E+59 или E-3",
    map_err_movie_season: "Филм не може имати помак сезоне или епизоде",
    map_err_duplicate: "Идентично мапирање већ постоји",
    sync_refresh: "Освежи ауторизацију",
    sync_refreshing: "Освежавање…",
    sync_authorize_opened: "Страница ауторизације је отворена — завршите у прегледачу",
    sync_auth_valid: "Ауторизација је важећа",
    sync_start_service_first: "Прво покрените сервис",
    sync_refresh_confirm_title: "Освежи ауторизацију",
    sync_refresh_confirm_message:
        "Освежити ауторизацију ручно сада? Ако је тренутни токен неважећи, страница ауторизације ће се отворити у прегледачу.",
    sync_refresh_confirm_ok: "Освежи",
    sync_test: "Тест ауторизације",
    sync_test_desc: "Провери да ли тренутне акредитиве функционишу",
    sync_testing: "Тестирање…",
    sync_test_ok: "Ауторизација ради",
    sync_test_fail:
        "Ауторизација није успела — конфигурација може бити погрешна или још није ауторизована. Притисните 'Освежи ауторизацију' у горњем десном углу.",
    sync_incomplete: "Конфигурација је непотпуна — попуните обавезна поља пре тестирања",

    // Config tab
    page_config: "Конфигурација",
    cfg_file_title: "Конфигурациони фајл",
    cfg_backup_title: "Резервна копија и враћање",
    cfg_backup_now: "Направи копију сада",
    cfg_backup_now_desc:
        "Упакуј тренутну конфигурацију у zip копију са временском ознаком",
    cfg_backup_done: "Конфигурација је сачувана",
    cfg_backup_list: "Резервне копије",
    cfg_backup_list_desc: "Чува до 5 копија — тренутно {count}",
    cfg_backup_empty: "Нема резервних копија",
    cfg_view: "Прикажи",
    cfg_restore: "Врати",
    cfg_delete: "Обриши",
    cfg_import: "Увези копију",
    cfg_import_desc: "Увези и врати конфигурацију из спољног zip фајла",
    cfg_restore_done: "Конфигурација враћена",
    cfg_restore_confirm_title: "Врати конфигурацију",
    cfg_restore_confirm_message:
        "Преписати тренутну конфигурацију копијом '{name}'? Ово се не може поништити.",
    cfg_import_confirm_title: "Увези и врати конфигурацију",
    cfg_import_confirm_message:
        "Увести ову копију и преписати тренутну конфигурацију? Ово се не може поништити.",
    cfg_delete_confirm_title: "Обриши резервну копију",
    cfg_delete_confirm_message: "Обрисати копију '{name}'?",
    cfg_reset_title: "Ресетовање",
    cfg_reset: "Ресетуј на подразумевано",
    cfg_reset_desc: "Врати сва подешавања на подразумеване вредности",
    cfg_reset_done: "Конфигурација ресетована на подразумевано",
    cfg_reset_confirm_title: "Ресетуј конфигурацију",
    cfg_reset_confirm_message:
        "Ресетовати на подразумевану конфигурацију? Тренутна конфигурација ће бити преписана — ово се не може поништити.",
    cfg_update_title: "Ажурирање",
    cfg_update_auto: "Аутоматски провери ажурирања",
    cfg_update_auto_desc:
        "Провери нова издања на GitHub-у при покретању и прикажи обавештење у прегледу",
    cfg_update_check: "Провери сада",
    cfg_update_check_desc: "Провери новију верзију на GitHub-у одмах",
    cfg_update_checking: "Провера…",
    cfg_update_check_failed: "Провера ажурирања није успела. Покушајте поново касније.",
    cfg_update_available: "Пронађена нова верзија v{version}",
    cfg_update_latest: "Имате најновију верзију v{version}",
    cfg_update_current_ver: "Тренутна верзија",
    cfg_update_latest_ver: "Последња верзија",
    cfg_update_up_to_date: "Актуелна верзија",
    cfg_update_install: "Преузми и инсталирај",

    // Update banner
    ov_update_available: "Доступна је нова верзија v{version}",
    ov_update_action: "Инсталирај ажурирање",
    ov_update_dismiss: "Прескочи ову верзију",
    ov_update_downloading: "Преузимање ажурирања…",
    ov_update_failed: "Ажурирање неуспешно",
    ov_update_rate_limited:
        "Достигнуто је ограничење захтева за GitHub. Покушајте поново касније или промените мрежни чвор.",
    ov_update_checksum_mismatch:
        "Провера интегритета пакета није успела (SHA-256 се не поклапа). Инсталација је отказана; покушајте поново.",
    ov_update_extracting: "Распакивање ажурирања…",
    ov_update_installing: "Инсталирање нове верзије…",
    sys_privacy: "Приватност",
    sys_no_progress: "Онемогући извештавање о напретку у реалном времену",
    sys_no_progress_desc:
        "Током репродукције не шаљу се откуцаји напретка серверу Emby/Jellyfin; при излазу се пријављује коначна позиција ако је испод прага завршетка, у супротном се ставка означава као гледана",
    sys_brand_logo: "Прикажи област бренда",
    sys_brand_logo_desc:
        "Sakriva naziv brenda pored Kiseki ikone u gornjoj traci; sama ikona ostaje prekidač lokalne usluge",
    sys_brand_name: "Назив бренда",
    sys_brand_name_desc:
        "Оставите празно за аутоматску употребу уграђеног локализованог назива",
    sys_app_icon: "Прилагођена икона",
    sys_app_icon_desc:
        "Изаберите PNG слику за икону бренда у прозору; минимална резолуција је 512x512",
    sys_app_icon_choose: "Изабери слику",
    sys_app_icon_reset: "Ресетуј",
    sys_app_icon_saved: "Икона је ажурирана",
    sys_app_icon_reset_done: "Подразумевана икона је враћена",
    sys_app_icon_too_small:
        "Резолуција слике је прениска ({size}); потребно је најмање 512x512",
    sys_app_icon_invalid: "Изаберите важећу PNG слику",
    sys_ui_style: "Vizuelni stil",
    sys_ui_style_desc: "Kiseki brend stil (svih 12 starih paleta i dalje je dostupno)",
    sys_ui_style_classic: "Obsidian",
    sys_ui_style_charcoal: "Charcoal",
    sys_ui_style_slate: "Slate",
    sys_live_backdrop: "Замућење позадине уживо",
    sys_live_backdrop_desc:
        "Када је искључено, користи статички материјал ради стабилног скроловања; када је укључено, стварно замућује садржај иза прозора и тражи више перформанси",
    sys_material_blur: "Замућење позадине",
    sys_material_blur_desc:
        "Подесите радијус замућења материјала; више вредности јаче замућују садржај испод прозора",
    sys_center_nav: "Центрирај бочну траку",
    sys_center_nav_desc: "Вертикално центрирај картице бочне траке као групу",

    // Log levels
    log_error: "Error — само грешке",
    log_warn: "Warn — аномална стања",
    log_info: "Info — нормалне, свакодневне операције",
    log_debug: "Debug — отклањање грешака",
    log_trace: "Trace — пуна детаљност",

    // Logs page
    page_logs: "Логови",
    logs_app: "Лог апликације",
    logs_mpv: "mpv лог",
    logs_filter: "Филтрирај…",
    logs_clear: "Очисти",
    logs_clear_confirm: "Потврдити?",
    logs_clearing: "Чишћење…",
    logs_bottom: "↓ На дно",
    logs_empty: "Чека се испис лога…",
    logs_no_mpv: "mpv лог није пронађен — кликните 'Изабери mpv лог' за учитавање",
    logs_lines: "редова",
    logs_loading_older: "Учитавање старијих логова…",
    logs_scroll_older: "Померите нагоре за учитавање старијих логова",
    logs_open_folder: "Отвори фасциклу логова",
    logs_pick_mpv: "Изабери mpv лог",
    logs_reset_mpv: "Ресетуј на подразумевано",
    logs_reset_mpv_title: "Врати се на подразумевани mpv лог у фасцикли логова",
    logs_anon: "Анонимно",
    logs_anon_title:
        "Сакрива ID уређаја, токене, IP адресе, корисничке ID-јеве, хост URL-ове и Bangumi / Trakt корисничка имена само у приказу, згодно за дељење снимака екрана; лог фајл се не мења — цензурисање фајла и даље се управља прекидачем 'Осетљиви текст'",

    // About modal
    about_thanks: "Захвалнице",
    about_thanks_desc: "за бескрајну инспирацију",
    about_version_label: "Верзија",

    // Autostart toasts
    autostart_on: "Покретање при пријави је укључено",
    autostart_off: "Покретање при пријави је искључено",

    // Font size options
    font_12: "12px (компактно)",
    font_13: "13px (подразумевано)",
    font_14: "14px (удобно)",
    font_15: "15px (велико)",
    font_16: "16px (веома велико)",

    // Download
    page_download: "Преузимања",
    dl_folder: "Фасцикла за преузимање",
    dl_folder_desc: "Оставите празно за подразумевани директоријум система",
    dl_browse: "Прегледај…",
    dl_placeholder: "",
    dl_path_error: "Путања не постоји, проверите унос",

    // Bangumi duplicate throttle
    sys_bangumi_dup: "Дозволи дупликат ознаке",
    sys_bangumi_dup_desc:
        "Када је укључено, поново означава исту епизоду/филм сваки пут када завршите са гледањем; када је искључено, активира се дедупликација са ограничењем: иста ставка се означава само једном у оквиру прозора ограничења постављеног испод",
    sys_bangumi_dup_throttle: "Време ограничења дупликат ознака (секунде)",
    sys_bangumi_dup_throttle_desc:
        "Активно када је Дозволи дупликат ознаке искључено: иста ставка се бележи највише једном у оквиру овог броја секунди; минимум 120 секунди",

    // TMDB
    sys_tmdb: "TMDB интеграција",
    sys_tmdb_key: "API кључ",
    sys_tmdb_key_desc:
        "TMDB API кључ за преузимање метаподатака који недостају на медијском серверу током синхронизације.",
    sys_tmdb_api_link: "Направите API кључ",
    sys_tmdb_key_placeholder: "",

    // ── Brand refresh (v7) — English fallback ────────────────────────────────
    nav_top_overview: "Почетна",
    nav_top_play: "Play",
    nav_top_sync: "Sync",
    nav_top_logs: "Logs",
    nav_top_prefs: "Prefs",
    sub_player: "Player",
    sub_version_prefer: "Верзија и титлови",
    sub_bangumi: "Bangumi",
    sub_trakt: "Trakt",
    sub_logs_app: "Kiseki Log",
    sub_logs_mpv: "mpv Log",
    sub_prefs_system: "Систем",
    sub_prefs_network: "Мрежа и преузимања",
    sub_prefs_config: "Config File",
    topbar_coachmark: "Click the Kiseki icon to start or stop the local service anytime",
    topbar_coachmark_dismiss: "Got it",
    sys_ui_style_kiseki: "Kiseki (default)",
    sys_nav_style: "Topbar Navigation Style",
    sys_nav_style_desc: "Soft capsule or borderless subtle glow",
    sys_nav_style_boxed: "Soft capsule",
    sys_nav_style_flat: "Borderless",
    sys_bg_atmos: "Background Atmosphere",
    sys_bg_atmos_desc: "Clean / faint corner haze / blurred top mist",
    sys_bg_atmos_none: "Clean (default)",
    sys_bg_atmos_corners: "Faint corner haze",
    sys_bg_atmos_mist: "Blurred top mist",
    sys_motion_level: "Motion",
    sys_motion_level_desc:
        "Controls logo transitions, dial rotation, and view animations; follows system reduced motion",
    sys_motion_level_flow10: "Standard",
    sys_motion_level_static: "Reduced (static)",
    sys_pause_dial_on_blur: "Pause dial when unfocused",
    sys_pause_dial_on_blur_desc:
        "Pause the home dial rings while another app has focus to reduce overhead. Turn off to keep spinning when visible (always paused when minimized).",
    sys_topbar_status: "Show port and uptime in the topbar",
    sys_topbar_status_desc:
        "Shows the local address and uptime next to the Kiseki icon; when off they stay in the hover tooltip",
    sys_recent_history: "Recent Sync History",
    sys_persist_recent_syncs: "Keep recent syncs on this device",
    sys_persist_recent_syncs_desc:
        "Turning this off clears the local file immediately and stops writing new records",
    sys_recent_sync_limit: "Retention Limit",
    sys_recent_sync_limit_desc: "Default 100 records; 0 means no limit",
    sys_timeline_interaction: "Интеракција са чворовима временске линије",
    sys_timeline_node_action: "Радња кликом на чвор временске линије",
    sys_timeline_node_action_desc:
        "Подразумевано отвара страницу ставке на медијском серверу без чувања акредитива; пребацивањем на директну репродукцију локално се безбедно чувају подаци сесије при наредним Emby / Jellyfin репродукцијама у прегледачу.",
    sys_timeline_action_open_web: "Отвори страницу медија",
    sys_timeline_action_direct_play: "Директно покрени плејер",
    sys_timeline_episode_target: "Циљна епизода за репродукцију",
    sys_timeline_episode_target_desc:
        "Одређује циљну епизоду и позицију наставка строго на основу тренутног стања гледања на медијском серверу.",
    sys_timeline_target_exact: "Тачно забележена епизода",
    sys_timeline_target_next_unwatched: "Следећа непогледана епизода у сезони",
    sys_clear_sessions: "Обриши сачуване медијске сесије",
    sys_clear_sessions_desc:
        "На овом уређају је тренутно сачувано сесија медијског сервера: {count}",
    sys_clear_sessions_empty:
        "На овом уређају је тренутно сачувано сесија медијског сервера: 0",
    sys_clear_sessions_btn: "Обриши",
    sys_clear_sessions_done: "Обрисано сачуваних медијских сесија: {count}",
    sys_clear_sessions_failed: "Брисање сачуваних медијских сесија није успело",
    sys_reopen_onboarding: "Reopen Setup Guide",
    sys_reopen_onboarding_desc:
        "Walk through the 3 steps again: local player, browser userscript and optional sync",
    sys_reopen_onboarding_action: "Open",
    net_proxy_section: "Proxy",
    net_download_section: "Download & Preload",
    ov_day_today: "Today",
    ov_day_yesterday: "Yesterday",
    ov_day_unknown: "Непознат датум",
    ov_load_more: "Load more",
    ov_recent_sync_partial: "Partial sync",
    ov_target_unmatched: "Unmatched · bind mapping",
    ov_target_search: "Search",
    ov_target_backfill_items: "+{count} backfilled",
    ov_diag_copy: "Copy diagnostic",
    ov_diag_copy_tip: "Copy a sanitized diagnostic snapshot for bug reports",
    ov_diag_copied: "Diagnostic copied",
    ov_diag_copy_failed: "Failed to copy diagnostic",
    ov_empty_stopped_title: "Local service stopped",
    ov_empty_stopped_sub:
        "Click the Kiseki icon in the top-left corner to start the local service again.",
    ov_empty_waiting_title: "Waiting for your trail",
    ov_empty_waiting_sub:
        "Start playing on Emby or Jellyfin in your browser and sync records will quietly gather here.",
    ov_home_facade_records_sub: "Након спуштања завесе, овај тренутак остаје.",
    ov_home_timeline_lift: "Прикажи Timeline",
    ov_home_curtain_pull: "Прикажи бројчаник",
    ov_empty_ready_title: "Local bridge ready",
    ov_empty_ready_sub:
        "No sync service is enabled, so Kiseki simply hands browser playback to your local player.",
    ov_empty_ready_cta: "Enable Bangumi / Trakt sync →",
    logs_diag_copy: "Copy recent failure diagnostic",
    logs_diag_copy_tip:
        "Copy the sanitized Markdown snapshot of the latest Bangumi failure",
    logs_diag_copied: "Diagnostic copied",
    logs_diag_none: "No recent failure diagnostic to copy",
    test_connection: "Test connection",
    sys_trakt_connection: "Trakt Connection",
    sys_trakt_connection_desc:
        "Sign in with the built-in Kiseki app in one click — no keys required",
    sys_trakt_credentials: "Trakt Credentials",
    sys_trakt_custom_client_desc: "Currently using the app you registered on Trakt",
    trakt_login: "Sign in to Trakt",
    trakt_login_waiting: "Waiting for browser confirmation…",
    trakt_login_cancel: "Cancel",
    trakt_login_code_hint: "If the code is not filled in: {code} (click to copy)",
    trakt_login_opened: "Activation page opened in your browser — please confirm",
    trakt_login_failed: "Trakt sign-in failed",
    trakt_code_copied: "Code copied",
    trakt_connected: "Connected",
    trakt_connected_user: "Connected · @{username}",
    trakt_reauth: "Sign in again",
    trakt_switch_builtin: "Switch to built-in Kiseki login",
    trakt_switched_builtin: "Switched to the built-in Kiseki login",
    trakt_custom_client_tag: "Custom Client ID",
    trakt_advanced_title: "Advanced: use a custom Trakt API app",
    trakt_advanced_desc:
        "Only needed if you want to use an app you registered on trakt.tv",
    trakt_invalid_client:
        "This Client ID is no longer valid — switch to the built-in Kiseki login in one click.",
    trakt_invalid_client_custom:
        "This Client ID is no longer valid — check the Client ID and Client Secret of your own Trakt app under Advanced.",
    trakt_no_client:
        "This build ships without a Trakt Client ID; enter your own app Client ID here.",
    trakt_attribution: "Kiseki uses Trakt but is not endorsed or certified by Trakt.",
    trakt_status_expired: "The code expired, please sign in again",
    trakt_status_denied: "Authorization was denied in the browser",
    trakt_status_error: "Something went wrong during authorization",
    onboarding_title: "Get started with Kiseki",
    onboarding_sub:
        "Three short steps cover the essential setup — everything stays adjustable in Prefs",
    onboarding_step_player: "Local player",
    onboarding_step_userscript: "Browser script",
    onboarding_step_sync: "Optional sync",
    onboarding_next: "Next",
    onboarding_back: "Back",
    onboarding_skip: "Skip",
    onboarding_finish: "Finish and enter Kiseki",
    onboarding_player_title: "Choose your local player",
    onboarding_player_desc:
        "These players were detected automatically — click one to configure it, or pick the executable manually.",
    onboarding_player_detecting: "Detecting local players…",
    onboarding_player_none:
        "No player was detected — please pick the executable manually.",
    onboarding_player_recommended: "Recommended",
    onboarding_player_browse: "Choose executable manually",
    onboarding_player_selected: "Selected: {path}",
    onboarding_player_saved: "Player configuration saved",
    onboarding_userscript_title: "Install the browser userscript",
    onboarding_userscript_desc:
        "When you press play on Emby or Jellyfin, the script hands playback to your local player and Kiseki syncs it in the background.",
    onboarding_userscript_greasy: "Open Greasy Fork page",
    onboarding_userscript_direct: "Install kiseki.user.js directly",
    onboarding_userscript_ext:
        "Requires a userscript manager such as Tampermonkey or Violentmonkey.",
    onboarding_userscript_migrate:
        "If you previously installed the legacy etlp userscript, switch to kiseki.user.js and disable the old one to avoid duplicate triggers.",
    onboarding_sync_title: "Optional sync services",
    onboarding_sync_desc:
        "Handing browser playback to your local player is already enough; connect sync only when you want progress tracked automatically.",
    onboarding_sync_bangumi: "Configure Bangumi sync",
    onboarding_sync_trakt: "Sign in to Trakt",
    onboarding_sync_trakt_waiting: "Waiting for browser confirmation…",
    onboarding_sync_trakt_connected: "Trakt connected",
    onboarding_sync_trakt_code: "If the code is not filled in: {code} (click to copy)",
    onboarding_sync_cancel: "Cancel",
    onboarding_sync_skip_note: "You can skip for now and enable it later under Sync.",

    // Settings polish
    field_show: "Show",
    field_hide: "Hide",
    close_label: "Close",
    tag_expand_more: "+{count} ▾",
    tag_collapse: "Collapse ▴",
    bgm_test_short: "Test",
    bgm_group_sync: "Matching & Sync",
    bgm_group_mapping: "Custom Subject Mapping",
    bgm_group_advanced: "Advanced",
    trakt_not_connected_title: "Trakt account not connected",
    trakt_not_connected_desc: "Sign in to sync your viewing history automatically",

    // Phase 10 visual polish & modernized settings
    sys_accent_color: "Accent Color",
    sys_accent_color_desc:
        "Monochrome ink by default, or pick any tint from the palette for active controls",
    accent_mono: "Monochrome (default)",
    accent_lavender: "Lavender",
    accent_rose: "Rose",
    accent_cobalt: "Cobalt",
    accent_amber: "Amber",
    accent_teal: "Teal",
    accent_coral: "Coral",
    accent_custom: "Custom color",
    sync_host_scope: "Active Servers",
    sync_host_scope_desc:
        "Applies to all Emby / Jellyfin servers by default, or restrict to specific domains",
    sync_host_scope_all: "All servers",
    sync_host_scope_custom: "Specific domains",
    vp_filter_empty: "Not configured",
    vp_filter_edit: "Edit rule",
    unit_eps: "eps",
    unit_items: "items",
    unit_files: "files",
    trakt_limit_hint:
        "If Trakt says you hit the connected-apps limit, revoke an old app under Trakt Connected Apps and try again.",
    onboarding_bgm_configured: "Configured",
    onboarding_bgm_collapse: "Hide",
    onboarding_bgm_edit: "Edit",
    onboarding_bgm_get_token: "Get Access Token ↗",
    onboarding_bgm_save: "Save & Enable",
    onboarding_bgm_saved: "Bangumi sync saved and enabled",
    onboarding_bgm_token_required: "Please enter a Bangumi Access Token first",
    ov_addr_copied: "Copied {addr}",
    ov_copy_addr_tip: "Click to copy {addr}",
    ov_dial_start_tip: "Click to start the local service",
    ov_dial_stop_tip: "Click to stop the local service",
    ov_node_open_tip: "Open in {server}",
    ov_node_direct_play_tip: "Кликните за директну репродукцију",
    ov_node_direct_play_tip_with_web:
        "Кликните за директну репродукцију · Ctrl+клик или средњи клик за отварање странице",
    ov_node_open_web_btn: "Отвори страницу ставке у {server}",
    ov_replay_starting: "Покретање плејера: {title}",
    ov_replay_err_401_opened:
        "Пријава на медијски сервер је истекла — локална сесија је обрисана и страница ставке је отворена.",
    ov_replay_err_401:
        "Пријава на медијски сервер је истекла — локална сесија је обрисана.",
    ov_replay_err_403_opened:
        "Медијски сервер је одбио приступ (ограничење истовремености, дозвола или политике) — страница је отворена ради провере.",
    ov_replay_err_403:
        "Медијски сервер је одбио приступ (ограничење истовремености, дозвола или политике).",
    ov_replay_err_player_missing:
        "Подешени локални плејер није пронађен — проверите путању плејера у Подешавањима.",
    ov_replay_err_offline:
        "Локални сервис није покренут — покрените сервис пре директне репродукције.",
    ov_replay_err_404: "Ставка није пронађена на медијском серверу (404).",
    ov_replay_err_no_sources: "Медијски сервер није вратио изворе за репродукцију.",
    ov_replay_err_redirect: "Разрешавање URL адресе преусмеравања стрима није успело.",
    ov_replay_err_429:
        "Медијски сервер је ограничио захтеве (429) — покушајте поново ускоро.",
    ov_replay_err_5xx:
        "Медијски сервер је вратио грешку сервера (5xx) — покушајте поново ускоро.",
    ov_replay_err_timeout:
        "Истекло је време за повезивање са медијским сервером (10 s) — проверите везу и покушајте поново.",
    ov_replay_err_network:
        "Није могуће повезивање са медијским сервером — проверите мрежу и статус сервера.",
    ov_pb_failed_toast: "Покретање плејера није успело: {title}",
    ov_unmatched_short: "Unmatched",
    ov_search_in_bgm: "Search “{title}” on Bangumi",
    logs_latest: "↓ Latest",

    // Navigation shell, timeline polish & appearance options
    sys_nav_layout: "Распоред навигације",
    sys_nav_layout_desc:
        "Подразумевано горња трака или пребацивање на склопиву бочну траку",
    sys_nav_layout_topbar: "Горња трака",
    sys_nav_layout_console: "Бочна трака",
    sys_platform_columns: "Колоне платформи",
    sys_platform_columns_desc:
        "Подразумевано компактан ток у реду или фиксне колоне поравнате по Bangumi / Trakt",
    sys_platform_columns_compact: "Компактно",
    sys_platform_columns_equal: "Једнаке колоне",
    sys_air_depth: "Дубина ваздуха",
    sys_air_depth_desc: "Неутралан горњи сјај и веома блага доња атмосфера",
    side_collapse: "Скупи бочну траку",
    side_expand: "Прошири бочну траку",
    ov_day_meta: "{date} · {count} ставки",
    ov_day_count: "{count} ставки",
    ov_day_fail_count: "{count} неуспелих",
    ov_day_fail_jump_tip: "Пређи на данашње неуспеле записе",
    ov_today_digest: "Данас",
    ov_today_tick_failed: "Синхронизација није успела",
    ov_recent_sync_extra_items: "Допуњено {count} ставки",

    // Settings IA, unified proxy, onboarding residency & sync coachmark
    sub_prefs_appearance: "Изглед",
    sub_sync_records: "Записи и обавештења",
    sub_logs_settings: "Подешавања евиденције",
    pl_playlist: "Плејлиста",
    app_group_theme: "Тема и боје",
    app_group_layout: "Навигација и распоред",
    app_group_display: "Приказ и типографија",
    app_group_motion: "Атмосфера и покрет",
    net_proxy_address: "Адреса проксија",
    net_proxy_address_desc:
        "Важи за HTTP/HTTPS захтеве и mpv. Подржава http://, https:// или host:port (подразумевано http://); SOCKS5 није подржан. Празно искључује",
    net_proxy_err_scheme:
        "Прокси протокол {scheme}:// није подржан — користите http:// или https://",
    net_proxy_err_invalid:
        "Неисправна адреса проксија — нпр. 127.0.0.1:7890 или http://127.0.0.1:7890",
    net_proxy_https_notice:
        "https:// значи TLS везу ка самом прокси серверу (локални прокси обично користи http://), а mpv има ограничену подршку за https:// прокси",
    net_proxy_legacy_split_notice:
        "Још су активне старије одвојене HTTP/HTTPS вредности; притисните Enter или Обједини и сачувај",
    net_proxy_unify_save: "Обједини и сачувај",
    sys_silent_start_disabled_desc:
        "Прво укључите аутопокретање — тихо покретање важи само при пријави; ручно покретање увек приказује главни прозор",
    onboarding_residency_title: "Рад у позадини",
    onboarding_residency_desc:
        "Затварањем прозора Kiseki остаје у треју како би позадинска синхронизација наставила рад.",
    onboarding_sync_notify_note:
        "Обавештења синхронизације се подразумевано приказују само при грешкама — подесите у Синхронизација › Записи и обавештења.",
    sync_coachmark_body:
        "Обавештења синхронизације се подразумевано приказују само при грешкама — подесите у Синхронизација › Записи и обавештења.",
    sync_coachmark_action: "Подешавања",
    sync_coachmark_dismiss: "У реду",
};
