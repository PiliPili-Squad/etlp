import { zhCN } from "./zh-CN";

export const tr: typeof zhCN = {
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
    ov_recent_sync: "Son Eşitleme",
    ov_recent_sync_clear: "Temizle",
    ov_recent_sync_clear_failed: "Failed to clear recent sync history",
    ov_recent_sync_empty: "Son eşitleme etkinliği yok",
    ov_recent_sync_completed: "İzleme eşitlemesi",
    ov_recent_sync_backfill: "Geçmiş tamamlama",
    ov_recent_sync_already: "Zaten izlendi",
    ov_recent_sync_failed: "Senkronizasyon hatası",
    ov_recent_sync_open_mapping_tip: "Kural eklemek için Bangumi ID eşlemesini aç",
    ov_recent_sync_multi_bgm: "{count} Bangumi kaydı",
    ov_recent_sync_movie: "Film",
    ov_recent_sync_backfill_eps: "Tamamlanan {range}",
    ov_recent_sync_plus_eps: "Tamamlanan {count} böl.",
    sys_notifications: "Bildirimler",
    sys_sync_notify_mode: "Eşitleme Sonucu Bildirimleri",
    sys_sync_notify_mode_desc:
        "Bangumi / Trakt eşitleme sonuçları için masaüstü bildirimlerinin gösterilip gösterilmeyeceğini kontrol eder (oturum başına en fazla bir açılır pencereye toplanır)",
    sys_sync_notify_off: "Kapalı",
    sys_sync_notify_failure_only: "Yalnızca Hatalar",
    sys_sync_notify_all: "Tüm Sonuçlar",

    // App
    app_name: "Kiseki",

    // Common
    add: "Ekle",
    add_placeholder: "Yazın ve eklemek için Enter'a basın",
    open_dir: "Klasörü Aç",
    loading: "Yapılandırma yükleniyor…",

    // Overview
    page_overview: "Genel Bakış",
    ov_service: "Yerel Servis",
    ov_running: "Çalışıyor",
    ov_stopped: "Durduruldu",
    ov_port: "Port",
    ov_port_desc: "Yerel dinleme adresi",
    ov_uptime: "Çalışma Süresi",
    ov_uptime_desc: "Servis başlatılmasından bu yana",
    ov_address: "Adres",
    ov_address_desc: "Yalnızca localhost",
    ov_config: "Yapılandırma",
    ov_config_file: "Yapılandırma Dosyası",
    ov_config_file_desc: "Görüntüle veya harici düzenleyicide aç",
    ov_edit_config: "Yapılandırmayı Düzenle",
    ov_restart: "Servisi Yeniden Başlat",
    ov_restart_desc:
        "Servisi durdur, kaynakları serbest bırak ve en son yapılandırmayla yeniden başlat",
    ov_about: "Hakkında",
    ov_about_desc: "Sürüm bilgisi ve açık kaynak teşekkürleri",
    ov_view: "Görüntüle",
    ov_start: "Başlat",
    ov_stop: "Durdur",

    // Toasts
    toast_started: "Servis {port} portunda başlatıldı",
    toast_stopped: "Servis durduruldu",
    toast_restarted: "Servis {port} portunda yeniden başlatıldı",
    toast_start_failed: "Servis başlatılamadı",
    toast_stop_failed: "Servis durdurulamadı",
    toast_restart_failed: "Servis yeniden başlatılamadı",
    toast_open_failed: "Açılamadı",
    sync_not_configured: "Henüz yapılandırılmadı — önce alanları doldurun",

    // Player
    page_player: "Oynatıcı",
    pl_type: "Oynatıcı Türü",
    pl_type_desc: "Yerel medya oynatıcı seçin",
    pl_startup: "Başlatma Seçenekleri",
    pl_fullscreen: "Tam Ekran",
    pl_fullscreen_desc: "Oynatıcıyı tam ekran modunda başlat",
    pl_mute: "Sessiz Başlat",
    pl_mute_desc: "Sessiz başlat (mpv --mute=yes)",
    pl_pretty_title: "Güzel Başlık",
    pl_pretty_title_desc: "Oynatıcı pencere başlığının başına sunucu adını ekle",
    pl_kill_start: "Başlatmada Sonlandır",
    pl_kill_start_desc: "Başlatmada mevcut oynatıcı işlemlerini sonlandır",
    pl_path: "Oynatıcı Yolu",
    pl_path_desc:
        "İsteğe bağlı; girildiğinde önce bu yol başlatılır, boş bırakılırsa seçili oynatıcı PATH içinde aranır",
    pl_browse: "Gözat…",
    pl_path_error: "Yol bulunamadı — girişi kontrol edin",
    pl_path_conflict:
        "Bu yol {detected} oynatıcısını gösteriyor ve seçili {selected} ile uyuşmuyor; başlatmada yine bu yol önceliklidir — türü kontrol edin veya yolu temizleyin",
    pl_path_unrecognized:
        "Dosya adı bilinen bir oynatıcı olarak tanınmadı; bu yol yine öncelikli olarak {selected} argümanlarıyla başlatılacak",
    pl_progress_support:
        "İlerleme raporlaması: mpv / IINA tam desteklenir — oynatma sırasında gerçek zamanlı güncellemeler, çıkışta devam pozisyonu kaydı, izlendi olarak işaretleme, Trakt / Bangumi ile senkronizasyon ve bölüm bazında takip. Diğer oynatıcılar yalnızca son pozisyonu kaydeder ve çıkışta senkronize eder, gerçek zamanlı raporlama yoktur; VLC tüm sezonu arka arkaya oynatır, MPC ve dandanplay tek bölüm içindir, PotPlayer'da pozisyon okuma yalnızca Windows'ta çalışır",

    // Version prefer
    page_vp: "Sürüm Tercihi",
    vp_priority: "Sürüm Öncelik Sırası",
    vp_keywords: "Sürüm Etiketleri",
    vp_keywords_desc:
        "Aynı bölüm için birden fazla dosya olduğunda, yolu bu listedeki en üst etiketi içeren dosya seçilir. Örnek: «TeamX → GroupA → StreamB» — üç sürüm de mevcutsa TeamX seçilir; yoksa GroupA; ve devam eder",
    vp_keywords_placeholder: "örn. TeamX, GroupA, StreamB",
    vp_playlist: "Oynatma Listesi Sürüm Stratejisi",
    vp_playlist_desc:
        "Sezon oynatma listesindeki diğer bölümlerin sürüm seçimini kontrol eder (şu an oynatılan bölüm değişmeden kalır)",
    vp_playlist_follow_only: "Yalnızca Mevcutu İzle",
    vp_playlist_follow_with_prefer: "İzle + Tercih Yedek",
    vp_playlist_prefer_only: "Yalnızca Tercih Sırası",
    vp_playlist_prefer_only_empty_hint:
        "Henüz etkin sürüm etiketi yapılandırılmadı — bir anahtar kelime ekleyene kadar geçici olarak mevcut sürümü izleme mantığına dönülüyor.",
    vp_subtitle: "Altyazı Tercihi",
    vp_sub_priority: "Altyazı Önceliği",
    vp_sub_priority_desc: "Altyazı parça anahtar kelimelerini sırayla eşleştir",
    vp_sub_priority_placeholder: "örn. Simplified, CHS",
    vp_sub_extract: "Sürümler Arası Altyazı Çıkarımı",
    vp_sub_extract_desc: "Mevcut sürümde altyazı yoksa diğer sürümlerden altyazı çıkar",
    vp_sub_extract_placeholder: "örn. CHS, Simplified",
    vp_limits: "Oynatma Listesi Sınırları",
    vp_max_eps: "Oturum Başına Maks. Bölüm",
    vp_max_eps_desc:
        "Bu sınıra ulaşıldığında bölümler kesilir; 0 veya boş sınırsız anlamına gelir (önerilen: 10–100)",
    vp_filter: "Sürüm Parmak İzi",
    vp_filter_desc:
        "Geçerli oynatma dosyasının yolundan sürüm özelliklerini «parmak izi» olarak çıkarır. Yalnızca tam olarak aynı özellik kümesiyle eşleşen bölümler oynatma listesine eklenir, böylece tüm sezon aynı sürüme kilitlenir. Örnek: regex mevcut dosyada «TeamX» ve «1080p» ile eşleşirse, yalnızca her iki kelimeyi de içeren bölümler dahil edilir (boş bırakın = devre dışı)",
    vp_filter_placeholder: "örn. |TeamX|1080p|CHS",
    vp_filter_valid: "Geçerli regex",
    vp_filter_invalid: "Geçersiz regex",

    // Network
    page_network: "Ağ",
    net_proxy_http: "HTTP Proxy",
    net_proxy_https: "HTTPS Proxy",
    net_proxy_socks5: "SOCKS5 Proxy",
    net_proxy_desc:
        "Sadece host:port girin; tam URL yapıştırarak şemayı otomatik algılayın; devre dışı için boş bırakın",
    net_proxy_https_desc:
        "Şifreli (HTTPS) bağlantılar için kullanılır; boşsa HTTP proxy'ye döner; HTTP ile aynı format",
    net_proxy_socks5_desc:
        "Tüm protokol trafiğini proxy'ler; HTTP tüneli olmayan ağlar için idealdir; devre dışı bırakmak için boş bırakın",
    net_proxy_enabled: "Proxy'yi Etkinleştir",
    net_proxy_enabled_desc:
        "Devre dışıyken URL korunur ancak tüm bağlantılar doğrudan yapılır; özel IP'ler (192.168.x, 10.x) her zaman otomatik olarak atlanır",
    net_skip_tls: "TLS Doğrulamasını Atla",
    net_skip_tls_desc: "Öz imzalı sertifikalı medya sunucuları için — güvensiz",
    net_redirect: "Yönlendirme Tespiti",
    net_redirect_hosts: "Yönlendirme Kontrol Ana Bilgisayarları",
    net_redirect_hosts_desc:
        "Bu ana bilgisayarların akış URL'leri oynatıcıya gönderilmeden önce 30x yönlendirme için kontrol edilir (varsayılan olarak boş)",

    // System
    page_system: "Sistem",
    sys_appearance: "Görünüm",
    sys_theme: "Tema",
    sys_theme_desc: "Açık, koyu veya sisteme göre",
    sys_lang: "Dil",
    sys_lang_desc: "Arayüz dili",
    sys_theme_system: "Sistem",
    sys_theme_light: "Açık",
    sys_theme_dark: "Koyu",
    sys_lang_system: "Sistem",
    sys_display: "Ekran",
    sys_font_size: "Yazı Tipi Boyutu",
    sys_font_size_desc: "Arayüz metin boyutunu ayarla",
    sys_zoom: "Arayüz Yakınlaştırma",
    sys_zoom_desc: "HiDPI / yüksek çözünürlük için genel ölçekleme — geçerli DPR: {dpr}",
    sys_font: "Arayüz Yazı Tipi",
    sys_font_desc: "Arayüz yazı tipini seçin",
    sys_font_default: "Varsayılan (system-ui)",
    sys_startup: "Başlangıç",
    sys_autostart: "Oturum Açmada Başlat",
    sys_autostart_desc: "Sistem oturumu açıldığında uygulamayı otomatik başlat",
    sys_silent_start: "Sessiz Başlangıç",
    sys_silent_start_desc:
        "Yalnızca oturum açılışında tepsiye gizli başlat; elle başlatma her zaman ana pencereyi gösterir",
    sys_service: "Local Service",
    sys_listen_port: "Listen Port",
    sys_listen_port_desc:
        "Port used by the browser userscript to reach the local service. Changing it restarts the service automatically and must match the userscript port.",
    sys_listen_port_invalid: "Port must be between 1 and 65535; corrected automatically",
    sys_logs_title: "Günlükler",
    sys_log_level: "Günlük Seviyesi",
    sys_log_level_desc:
        "Hata ayıklama sırasında daha ayrıntılı çıktı için Debug ayarlayın",
    sys_log_max_size: "Maks. Günlük Boyutu (MB)",
    sys_log_max_size_desc: "Mevcut bu boyutu aştığında yeni dosyaya geç (20–200 MB)",
    sys_log_max_size_capped: "200 MB maksimumla sınırlandırıldı",
    sys_log_max_size_floored: "20 MB minimuma yükseltildi",
    sys_log_max_files: "Maks. Günlük Dosyası",
    sys_log_max_files_desc:
        "Tutulacak döndürülmüş günlük dosyası sayısı (1–14); en eskisi silinir",
    sys_log_max_files_capped: "14 dosya maksimumla sınırlandırıldı",
    sys_log_mask: "Hassas Tokenleri Maskele",
    sys_log_mask_desc: "Günlüklerdeki hassas metni yer tutucularla değiştir",
    sys_cache: "Önbellek",
    sys_cache_size: "Mevcut Önbellek Boyutu",
    sys_cache_size_desc: "Günlükler ve diğer çalışma önbelleğinin kullandığı disk alanı",
    sys_cache_clear: "Önbelleği Temizle",
    sys_cache_clear_desc: "Disk alanı boşaltmak için günlük dosyalarını temizle",
    cache_confirm_title: "Önbelleği Temizle",
    cache_confirm_message:
        "Önbellek temizlenmeden önce servis durdurulmalıdır, aksi takdirde yazılan günlükler tutarsız hale gelebilir. Servisin durdurulduğunu onaylıyor ve devam etmek istiyor musunuz?",
    cache_confirm_ok: "Temizle",
    cache_confirm_cancel: "İptal",
    cache_stop_first: "Önbelleği temizlemeden önce servisi durdurun",
    cache_cleared: "Önbellek temizlendi, {size} serbest bırakıldı",
    sys_general: "Genel",
    sys_about: "Hakkında",
    sys_about_desc: "Sürüm bilgisi ve açık kaynak teşekkürleri",
    sys_download: "İndirme",
    sys_speed_limit: "Hız Sınırı (MiB/s)",
    sys_speed_limit_desc:
        "İndirme ve ön önbellekleme tarafından kullanılan bant genişliğini sınırlar (MiB/s); 0 = sınırsız",
    sys_download_note:
        "Ön önbellekleme ve indirme modu, burada değil tarayıcı kullanıcı scripti komutlarıyla tetiklenir: scriptteki 'oynatırken önbelleğe al' ön önbellekleme, 'yalnızca indir' ise indirme modudur; indirme modu ayrıca medya sunucusu hesabınızın varlık indirmelerine izin vermesini gerektirir",
    sys_trakt: "Trakt.tv Scrobbling",
    sys_trakt_sync_note:
        "Oynatma tamamlandığında izlemeniz otomatik olarak Trakt ile senkronize edilir: yaklaşık %80 veya daha fazlasına ulaşmak bölümü izlendi olarak işaretler, daha azı işaretlenmemiş kalır; medya sunucusunda tamamladığınız aynı sezonun diğer bölümleri de işaretlenir, mevcut olanlar çoğaltılmaz. %80'in altında pozisyonunuz daha sonra devam etmek için kaydedilir ve sonraki bölüm 'İzlemeye Devam Et'te görünür; aynı bölümü tekrar oynatmak yeniden kaydeder — kısa aralığa izin verilip verilmediğini aşağıdaki 'kopyalara izin ver' anahtarı kontrol eder.",
    sys_trakt_enabled: "Trakt eşitlemesini etkinleştir",
    sys_trakt_enabled_desc: "Kapalıyken izleme verileri Trakt ile eşitlenmez",
    sys_trakt_setup_copy_failed: "Kopyalanamadı — seçip manuel olarak kopyalayın",
    sys_trakt_id: "Client ID",
    sys_trakt_id_desc:
        "İsteğe bağlı: boş bırakırsanız Kiseki yerleşik girişi kullanılır; yalnızca kendi Trakt uygulamanızı kullanıyorsanız doldurun",
    sys_trakt_id_placeholder: "İsteğe bağlı: kendi Trakt uygulamanızın Client ID'si",
    sys_trakt_secret: "Client Secret",
    sys_trakt_secret_desc:
        "İsteğe bağlı: yalnızca kendi gizli (confidential) Trakt uygulamanız için; boş bırakırsanız anahtarsız cihaz kodu girişi kullanılır",
    sys_trakt_secret_placeholder: "İsteğe bağlı: kendi uygulamanızın Client Secret'ı",
    sys_trakt_host: "Ana Bilgisayarı Etkinleştir",
    sys_trakt_host_desc:
        "Virgülle ayrılmış host anahtar kelimeleri, devre dışı için boş bırakın；örn. emby.local, 192.168.1",
    sys_trakt_host_placeholder: "örn. localhost, 192.168., emby.example.com",
    sys_trakt_dup: "Yeniden İşaretlemeye İzin Ver",
    sys_trakt_dup_desc:
        "Etkin olduğunda her tamamlama aynı bölümü/filmi yeniden işaretler; devre dışı olduğunda kısıtlama ile tekilleştirme uygulanır: aşağıdaki kısıtlama penceresi içinde aynı öğe tekrar tamamlandığında yalnızca bir kez işaretlenir (önceki backfill bölümleri her zaman tekilleştirilir)",
    sys_trakt_dup_throttle: "Yeniden İşaretleme Kısıtlaması (saniye)",
    sys_trakt_dup_throttle_desc:
        "'Yeniden İşaretlemeye İzin Ver' devre dışıyken etkin: aynı öğe bu kadar saniye içinde tekrar tamamlandığında yalnızca bir kez işaretlenir. Minimum 120 s",
    sys_bangumi: "Bangumi.tv Takibi",
    sys_bangumi_sync_note:
        "Oynatma tamamlandığında izlemeniz otomatik olarak Bangumi ile senkronize edilir: ≥ %80'e ulaşmak mevcut bölümü izlendi olarak işaretler, daha azı işaretlenmemiş kalır; medya sunucusunda tamamladığınız aynı sezonun diğer bölümleri de eklenir, mevcut olanlar çoğaltılmaz. İşaretlenecek bir şey yoksa (< %80 ve geçmiş yoksa), eserin durumu yalnızca gerçek oynatma süresi ≥ 20 saniyeyse 'izliyorum' olarak ayarlanır, aksi takdirde yanlışlıkla eklemeyi önlemek için atlanır.",
    sys_bangumi_enabled: "Bangumi eşitlemesini etkinleştir",
    sys_bangumi_enabled_desc: "Kapalıyken izleme verileri Bangumi ile eşitlenmez",
    sys_bangumi_host: "Ana Bilgisayarı Etkinleştir",
    sys_bangumi_host_desc:
        "Virgülle ayrılmış host anahtar kelimeleri, devre dışı için boş bırakın；örn. emby.local, 192.168.1",
    sys_bangumi_host_placeholder: "örn. localhost, 192.168., emby.example.com",
    sys_bangumi_user: "Kullanıcı Adı / UID",
    sys_bangumi_user_desc: "bgm.tv kullanıcı adı veya bgm.tv/user/123456'daki sayılar",
    sys_bangumi_user_placeholder: "örn. 123456",
    sys_bangumi_token: "Erişim Tokeni",
    sys_bangumi_token_desc:
        "next.bgm.tv/demo/access-token'de oluşturulur — devre dışı bırakmak için boş bırakın",
    sys_bangumi_token_placeholder: "Bangumi'yi devre dışı bırakmak için boş bırakın",
    sys_bangumi_private: "Özel Koleksiyon",
    sys_bangumi_private_desc:
        "Yeni senkronize edilen girişleri genel profilinizden gizle",
    sys_bangumi_genres: "Tür Filtresi",
    sys_bangumi_genres_desc:
        "Dizi türleriyle eşleştirilen regex; yalnızca eşleşen diziler senkronize edilir",
    sys_bangumi_genres_placeholder: "动画|anime",
    sys_bangumi_map: "ID Eşleştirmesi",
    sys_bangumi_map_desc:
        "Bir dizi veya filmi tmdb/imdb/tvdb'den tam Bangumi nesnesine sabitle; en yüksek önceliğe sahip. Üç sezon biçimi: tam sezon (S4), kapalı bölüm aralığı (S5E1~S5E50, yalnızca bölüm 1–50), açık aralık (S5E51++, bölüm 51'den itibaren). Sağdaki E±N yerel bölüm indeksini Bangumi sıralama numarasına kaydırır. Örnekler: tmdb:10000|type:tv|S4 -> bgm:20000|E+59; tmdb:10000|type:tv|S5E1~S5E50 -> bgm:20001; tmdb:10000|type:tv|S5E51++ -> bgm:20002; tmdb:10001|type:movie -> bgm:30000. Tür olmadan sezonden çıkarılır (sezon varlığı TV anlamına gelir, aksi halde film)",
    map_placeholder: "tmdb:10000|type:tv|S4 -> bgm:20000|E+59",
    map_check: "Kontrol Et ve Ekle",
    map_remove: "Kaldır",
    map_copy: "Kopyala",
    map_group_add: "Yeni Grup",
    map_group_name_placeholder: "Grup adı",
    map_group_add_confirm: "Oluştur",
    map_group_delete: "Grubu Sil",
    map_group_delete_confirm:
        '"{name}" grubunu ve tüm eşleştirmelerini silmek istiyor musunuz?',
    map_item_delete_title: "Eşlemeyi Kaldır",
    map_item_delete_confirm: "Bu giriş kaldırılsın mı?\n{entry}",
    map_group_default_label: "Varsayılan",
    map_export: "Dışa Aktar",
    map_export_done: "Eşleştirmeler dışa aktarıldı",
    map_import: "İçe Aktar",
    map_import_prefer: "İçe aktarılanı tercih et (yerel çakışmaların üzerine yaz)",
    map_import_done: "İçe aktarma tamamlandı: {added} eklendi, {replaced} değiştirildi",
    map_import_url: "URL'den İçe Aktar",
    map_import_url_placeholder: "https://example.com/bangumi_map.json",
    map_import_url_confirm: "İçe Aktar",
    cfg_backup_busy: "Yedekleniyor…",
    cfg_importing: "İçe aktarılıyor…",
    bgm_auto_mark_subject_watched: "Otomatik İzlendi İşaretle",
    bgm_auto_mark_subject_watched_desc:
        "Tüm ana bölümler izlendi olarak işaretlendiğinde, girdinin tamamını otomatik olarak izlendi şeklinde işaretler",
    bgm_history_follow_media_server: "Geçmiş Medya Sunucusunu İzler",
    bgm_history_follow_media_server_desc:
        "Bir medya sunucusu sezonu birden çok Bangumi koleksiyonuna karşılık geldiğinde, sunucunun oynatıldı olarak işaretlediği önceki koleksiyonlar da tamamlanır. Kapalıyken yalnızca izlediğiniz bölümün koleksiyonu tamamlanır.",
    bgm_mark_watching: "İzleniyor Olarak İşaretle",
    bgm_mark_watching_desc:
        "Açık: kısmen izlenen bir bölüm eseri izleniyor olarak işaretler. Kapalı: durum yalnızca bir bölüm tamamlandığında güncellenir.",
    map_err_empty: "Eşleştirme girin",
    map_err_format: "Yanlış biçim — 'LHS -> RHS' bekleniyor",
    map_err_provider: "Bilinmeyen sağlayıcı; yalnızca tmdb / imdb / tvdb desteklenir",
    map_err_provider_id: "Yanlış ID (tmdb/tvdb sayısal, imdb tt ile başlar)",
    map_err_type: "type tv veya movie olmalıdır",
    map_err_season: "Yanlış sezon; S4 gibi pozitif tam sayı bekleniyor",
    map_err_ep_range:
        "Geçersiz bölüm aralığı; S5E106~S5E157 (kapalı) veya S5E158++ (açık) kullanın; başlangıç bitiş değerinden büyük olamaz",
    map_err_subject: "Yanlış Bangumi nesne ID'si; pozitif tam sayı bekleniyor",
    map_err_offset: "Yanlış bölüm ofseti; E+59 veya E-3 gibi tam sayı bekleniyor",
    map_err_movie_season: "Filmde sezon veya bölüm ofseti olamaz",
    map_err_duplicate: "Aynı eşleştirme zaten mevcut",
    sync_refresh: "Yetkilendirmeyi Yenile",
    sync_refreshing: "Yenileniyor…",
    sync_authorize_opened: "Yetkilendirme sayfası açıldı — tarayıcıda tamamlayın",
    sync_auth_valid: "Yetkilendirme geçerli",
    sync_start_service_first: "Önce servisi başlatın",
    sync_refresh_confirm_title: "Yetkilendirmeyi Yenile",
    sync_refresh_confirm_message:
        "Yetkilendirmeyi şimdi manuel olarak yenilemek istiyor musunuz? Mevcut token geçersizse tarayıcınızda yetkilendirme sayfası açılacaktır.",
    sync_refresh_confirm_ok: "Yenile",
    sync_test: "Yetkilendirmeyi Test Et",
    sync_test_desc: "Mevcut kimlik bilgilerinin çalışıp çalışmadığını kontrol et",
    sync_testing: "Test ediliyor…",
    sync_test_ok: "Yetkilendirme çalışıyor",
    sync_test_fail:
        "Yetkilendirme başarısız — yapılandırma yanlış olabilir veya henüz yetkilendirilmemiş olabilir. Sağ üst köşedeki 'Yetkilendirmeyi Yenile'ye basın.",
    sync_incomplete: "Yapılandırma eksik — test etmeden önce gerekli alanları doldurun",

    // Config tab
    page_config: "Yapılandırma",
    cfg_file_title: "Yapılandırma Dosyası",
    cfg_backup_title: "Yedek ve Geri Yükleme",
    cfg_backup_now: "Şimdi Yedekle",
    cfg_backup_now_desc: "Mevcut yapılandırmayı zaman damgalı zip yedeğine paketle",
    cfg_backup_done: "Yapılandırma yedeklendi",
    cfg_backup_list: "Yedekler",
    cfg_backup_list_desc: "5 yedeğe kadar tutulur — şu anda {count}",
    cfg_backup_empty: "Henüz yedek yok",
    cfg_view: "Görüntüle",
    cfg_restore: "Geri Yükle",
    cfg_delete: "Sil",
    cfg_import: "Yedeği İçe Aktar",
    cfg_import_desc: "Harici zip dosyasından yapılandırmayı içe aktar ve geri yükle",
    cfg_restore_done: "Yapılandırma geri yüklendi",
    cfg_restore_confirm_title: "Yapılandırmayı Geri Yükle",
    cfg_restore_confirm_message:
        "Mevcut yapılandırmanın üzerine '{name}' yedeğini yazmak istiyor musunuz? Bu işlem geri alınamaz.",
    cfg_import_confirm_title: "Yapılandırmayı İçe Aktar ve Geri Yükle",
    cfg_import_confirm_message:
        "Bu yedeği içe aktarıp mevcut yapılandırmanın üzerine yazmak istiyor musunuz? Bu işlem geri alınamaz.",
    cfg_delete_confirm_title: "Yedeği Sil",
    cfg_delete_confirm_message: "'{name}' yedeğini silmek istiyor musunuz?",
    cfg_reset_title: "Sıfırlama",
    cfg_reset: "Varsayılana Sıfırla",
    cfg_reset_desc: "Tüm ayarları varsayılan değerlere geri yükle",
    cfg_reset_done: "Yapılandırma varsayılana sıfırlandı",
    cfg_reset_confirm_title: "Yapılandırmayı Sıfırla",
    cfg_reset_confirm_message:
        "Varsayılan yapılandırmaya sıfırlamak istiyor musunuz? Mevcut yapılandırmanın üzerine yazılacak — bu işlem geri alınamaz.",
    cfg_update_title: "Güncelleme",
    cfg_update_auto: "Güncellemeleri Otomatik Kontrol Et",
    cfg_update_auto_desc:
        "Başlatmada GitHub'da yeni sürümleri kontrol et ve genel bakışta bir istem göster",
    cfg_update_check: "Şimdi Kontrol Et",
    cfg_update_check_desc: "GitHub'da daha yeni bir sürümü hemen kontrol et",
    cfg_update_checking: "Kontrol ediliyor…",
    cfg_update_check_failed:
        "Güncellemeler kontrol edilemedi. Lütfen daha sonra tekrar deneyin.",
    cfg_update_available: "Yeni sürüm v{version} bulundu",
    cfg_update_latest: "En son sürüme sahipsiniz v{version}",
    cfg_update_current_ver: "Mevcut sürüm",
    cfg_update_latest_ver: "Son sürüm",
    cfg_update_up_to_date: "Güncel",
    cfg_update_install: "İndir ve kur",

    // Update banner
    ov_update_available: "Yeni sürüm v{version} mevcut",
    ov_update_action: "Güncellemeyi kur",
    ov_update_dismiss: "Bu Sürümü Atla",
    ov_update_downloading: "Güncelleme indiriliyor…",
    ov_update_failed: "Güncelleme başarısız",
    ov_update_rate_limited:
        "GitHub istek sınırına ulaşıldı. Daha sonra tekrar deneyin veya ağ düğümünü değiştirin.",
    ov_update_checksum_mismatch:
        "Güncelleme paketi bütünlük doğrulaması başarısız (SHA-256 uyuşmuyor). Kurulum iptal edildi; lütfen tekrar deneyin.",
    ov_update_extracting: "Güncelleme çıkarılıyor…",
    ov_update_installing: "Yeni sürüm yükleniyor…",
    sys_privacy: "Gizlilik",
    sys_no_progress: "Gerçek Zamanlı İlerleme Raporlamayı Kapat",
    sys_no_progress_desc:
        "Oynatma sırasında Emby/Jellyfin'e ilerleme sinyali gönderilmez; çıkışta tamamlanma eşiğinin altındaysa son konum bildirilir, aksi halde öğe izlendi olarak işaretlenir",
    sys_brand_logo: "Marka alanını göster",
    sys_brand_logo_desc:
        "Üst çubuktaki Kiseki simgesinin yanındaki marka adı metnini gizler; simgenin kendisi yerel hizmet düğmesi olarak kalır",
    sys_brand_name: "Marka Adı",
    sys_brand_name_desc:
        "Yerleşik yerelleştirilmiş marka adını otomatik kullanmak için boş bırakın",
    sys_app_icon: "Özel Simge",
    sys_app_icon_desc:
        "Pencere içindeki marka simgesi için PNG görseli seçin; minimum çözünürlük 512x512",
    sys_app_icon_choose: "Görsel Seç",
    sys_app_icon_reset: "Sıfırla",
    sys_app_icon_saved: "Simge güncellendi",
    sys_app_icon_reset_done: "Varsayılan simge geri yüklendi",
    sys_app_icon_too_small:
        "Görsel çözünürlüğü çok düşük ({size}); en az 512x512 gerekiyor",
    sys_app_icon_invalid: "Geçerli bir PNG görseli seçin",
    sys_ui_style: "Görsel Stil",
    sys_ui_style_desc: "Kiseki marka stili (12 eski palet kullanılmaya devam eder)",
    sys_ui_style_classic: "Obsidian",
    sys_ui_style_charcoal: "Charcoal",
    sys_ui_style_slate: "Slate",
    sys_live_backdrop: "Canlı Arka Plan Bulanıklığı",
    sys_live_backdrop_desc:
        "Kapalıyken kaydırmayı kararlı tutmak için statik malzeme kullanılır; açıkken pencerenin arkasındaki içerik gerçekten bulanıklaştırılır ve daha yüksek performans gerekir",
    sys_material_blur: "Arka Plan Bulanıklığı",
    sys_material_blur_desc:
        "Malzemenin bulanıklık yarıçapını ayarlar; yüksek değerler alttaki içeriği daha çok bulanıklaştırır",
    sys_center_nav: "Kenar Çubuğunu Ortala",
    sys_center_nav_desc: "Kenar çubuğu sekmelerini grup olarak dikey ortala",

    // Log levels
    log_error: "Error — yalnızca arızalar",
    log_warn: "Warn — anormal durumlar",
    log_info: "Info — normal, günlük işlemler",
    log_debug: "Debug — hata ayıklama",
    log_trace: "Trace — tam ayrıntı",

    // Logs page
    page_logs: "Günlükler",
    logs_app: "Uygulama Günlüğü",
    logs_mpv: "mpv Günlüğü",
    logs_filter: "Filtrele…",
    logs_clear: "Temizle",
    logs_clear_confirm: "Emin misiniz?",
    logs_clearing: "Temizleniyor…",
    logs_bottom: "↓ Alta Git",
    logs_empty: "Günlük çıktısı bekleniyor…",
    logs_no_mpv: "mpv günlüğü bulunamadı — yüklemek için 'mpv Günlüğü Seç'e tıklayın",
    logs_lines: "satır",
    logs_loading_older: "Eski günlükler yükleniyor…",
    logs_scroll_older: "Eski günlükleri yüklemek için yukarı kaydırın",
    logs_open_folder: "Günlük Klasörünü Aç",
    logs_pick_mpv: "mpv Günlüğü Seç",
    logs_reset_mpv: "Varsayılana Sıfırla",
    logs_reset_mpv_title: "Günlük klasöründeki varsayılan mpv günlüğüne geri dön",
    logs_anon: "Anonim",
    logs_anon_title:
        "Cihaz ID'lerini, tokenleri, IP'leri, kullanıcı ID'lerini, ana bilgisayar URL'lerini ve Bangumi / Trakt kullanıcı adlarını yalnızca görünümde gizler, ekran görüntüsü paylaşmak için kullanışlıdır; günlük dosyası değişmez — dosya sansürü 'Hassas Metin' anahtarına göre devam eder",

    // About modal
    about_thanks: "Teşekkürler",
    about_thanks_desc: "sonsuz ilham için",
    about_version_label: "Sürüm",

    // Autostart toasts
    autostart_on: "Oturum açmada başlatma etkinleştirildi",
    autostart_off: "Oturum açmada başlatma devre dışı bırakıldı",

    // Font size options
    font_12: "12px (kompakt)",
    font_13: "13px (varsayılan)",
    font_14: "14px (rahat)",
    font_15: "15px (büyük)",
    font_16: "16px (çok büyük)",

    // Download
    page_download: "İndirmeler",
    dl_folder: "İndirme Klasörü",
    dl_folder_desc: "Sistem varsayılanı için boş bırakın",
    dl_browse: "Gözat…",
    dl_placeholder: "",
    dl_path_error: "Yol mevcut değil, lütfen girişi kontrol edin",

    // Bangumi duplicate throttle
    sys_bangumi_dup: "Tekrar işaretlemeye izin ver",
    sys_bangumi_dup_desc:
        "Açıkken, her izleme tamamlandığında aynı bölüm/filmi yeniden işaretler; kapalıyken kısıtlamalı yineleme kaldırma etkinleşir: aynı öğe aşağıda belirlenen kısıtlama penceresi içinde yalnızca bir kez işaretlenir",
    sys_bangumi_dup_throttle: "Tekrar işaretleme kısıtlama süresi (saniye)",
    sys_bangumi_dup_throttle_desc:
        "Tekrar işaretlemeye izin ver kapalıyken etkin: aynı öğe bu saniye sayısı içinde en fazla bir kez kaydedilir; en az 120 saniye",

    // TMDB
    sys_tmdb: "TMDB Entegrasyonu",
    sys_tmdb_key: "API Anahtarı",
    sys_tmdb_key_desc:
        "Senkronizasyon sırasında medya sunucusunda eksik olan meta verileri almak için kullanılan TMDB API Anahtarı.",
    sys_tmdb_api_link: "API anahtarı oluştur",
    sys_tmdb_key_placeholder: "",

    // ── Brand refresh (v7) — English fallback ────────────────────────────────
    nav_top_overview: "Ana Sayfa",
    nav_top_play: "Play",
    nav_top_sync: "Sync",
    nav_top_logs: "Logs",
    nav_top_prefs: "Prefs",
    sub_player: "Player",
    sub_version_prefer: "Sürüm ve Altyazılar",
    sub_bangumi: "Bangumi",
    sub_trakt: "Trakt",
    sub_logs_app: "Kiseki Log",
    sub_logs_mpv: "mpv Log",
    sub_prefs_system: "Sistem",
    sub_prefs_network: "Ağ ve İndirmeler",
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
    sys_timeline_interaction: "Zaman Çizelgesi Düğüm Etkileşimi",
    sys_timeline_node_action: "Zaman Çizelgesi Düğüm Tıklama Eylemi",
    sys_timeline_node_action_desc:
        "Varsayılan olarak kimlik bilgisi kaydetmeden medya sunucusu öğe sayfasını açar; doğrudan oynatmaya geçildiğinde sonraki tarayıcı Emby / Jellyfin oynatmalarında oturum bilgileri cihazda güvenle kaydedilir.",
    sys_timeline_action_open_web: "Medya Sayfasını Aç",
    sys_timeline_action_direct_play: "Oynatıcıyı Doğrudan Başlat",
    sys_timeline_episode_target: "Bölüm Oynatma Hedefi",
    sys_timeline_episode_target_desc:
        "Hedef bölümü ve devam etme noktasını yalnızca medya sunucusunun anlık izleme durumuna göre belirler.",
    sys_timeline_target_exact: "Tam Kayıtlı Bölüm",
    sys_timeline_target_next_unwatched: "Sezondaki Sonraki İzlenmemiş Bölüm",
    sys_clear_sessions: "Kayıtlı Medya Oturumlarını Temizle",
    sys_clear_sessions_desc: "Bu cihazda şu anda {count} medya sunucusu oturumu kayıtlı",
    sys_clear_sessions_empty: "Bu cihazda şu anda kayıtlı 0 medya sunucusu oturumu var",
    sys_clear_sessions_btn: "Temizle",
    sys_clear_sessions_done: "{count} kayıtlı medya oturumu temizlendi",
    sys_clear_sessions_failed: "Kayıtlı medya oturumları temizlenemedi",
    sys_reopen_onboarding: "Reopen Setup Guide",
    sys_reopen_onboarding_desc:
        "Walk through the 3 steps again: local player, browser userscript and optional sync",
    sys_reopen_onboarding_action: "Open",
    net_proxy_section: "Proxy",
    net_download_section: "Download & Preload",
    ov_day_today: "Today",
    ov_day_yesterday: "Yesterday",
    ov_day_unknown: "Bilinmeyen tarih",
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
    ov_home_facade_records_sub: "Perde indikten sonra bu an kalır.",
    ov_home_timeline_lift: "Timeline'ı görüntüle",
    ov_home_curtain_pull: "Kadranı göster",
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
    ov_node_direct_play_tip: "Doğrudan oynatmak için tıklayın",
    ov_node_direct_play_tip_with_web:
        "Doğrudan oynatmak için tıklayın · Sayfayı açmak için Ctrl+tıklayın veya orta tıklayın",
    ov_node_open_web_btn: "{server} içinde öğe sayfasını aç",
    ov_replay_starting: "Oynatıcı başlatılıyor: {title}",
    ov_replay_err_401_opened:
        "Medya sunucusu oturumu sona erdi — yerel oturum temizlendi ve öğe sayfası açıldı.",
    ov_replay_err_401: "Medya sunucusu oturumu sona erdi — yerel oturum temizlendi.",
    ov_replay_err_403_opened:
        "Medya sunucusu erişimi reddetti (eşzamanlılık, izin veya ilke sınırı) — incelemek için sayfa açıldı.",
    ov_replay_err_403:
        "Medya sunucusu erişimi reddetti (eşzamanlılık, izin veya ilke sınırı).",
    ov_replay_err_player_missing:
        "Yapılandırılan yerel oynatıcı bulunamadı — Ayarlar'dan oynatıcı yolunu kontrol edin.",
    ov_replay_err_offline:
        "Yerel hizmet çevrimdışı — doğrudan oynatmadan önce hizmeti başlatın.",
    ov_replay_err_404: "Öğe medya sunucusunda bulunamadı (404).",
    ov_replay_err_no_sources: "Medya sunucusu oynatılabilir kaynak döndürmedi.",
    ov_replay_err_redirect: "Akış yönlendirme URL'si çözümlenemedi.",
    ov_replay_err_429:
        "Medya sunucusu isteği hız sınırına takıldı (429) — biraz sonra tekrar deneyin.",
    ov_replay_err_5xx:
        "Medya sunucusu bir sunucu hatası döndürdü (5xx) — biraz sonra tekrar deneyin.",
    ov_replay_err_timeout:
        "Medya sunucusuna bağlanma zaman aşımına uğradı (10 sn) — bağlantıyı kontrol edip tekrar deneyin.",
    ov_replay_err_network:
        "Medya sunucusuna ulaşılamadı — ağı ve sunucu durumunu kontrol edin.",
    ov_pb_failed_toast: "Oynatıcı başlatılamadı: {title}",
    ov_unmatched_short: "Unmatched",
    ov_search_in_bgm: "Search “{title}” on Bangumi",
    logs_latest: "↓ Latest",

    // Navigation shell, timeline polish & appearance options
    sys_nav_layout: "Gezinme Yerleşimi",
    sys_nav_layout_desc:
        "Varsayılan olarak üst çubuğu kullanın veya daraltılabilir kenar çubuğuna geçin",
    sys_nav_layout_topbar: "Üst çubuk",
    sys_nav_layout_console: "Kenar çubuğu",
    sys_platform_columns: "Platform Sütunları",
    sys_platform_columns_desc:
        "Varsayılan olarak kompakt satır içi akış veya Bangumi / Trakt'a göre hizalanmış sabit sütunlar",
    sys_platform_columns_compact: "Kompakt",
    sys_platform_columns_equal: "Eşit sütunlar",
    sys_air_depth: "Hava Derinliği",
    sys_air_depth_desc: "Nötr üst vurgu ve hafif alt atmosfer",
    side_collapse: "Kenar çubuğunu daralt",
    side_expand: "Kenar çubuğunu genişlet",
    ov_day_meta: "{date} · {count} öğe",
    ov_day_count: "{count} öğe",
    ov_day_fail_count: "{count} başarısız",
    ov_day_fail_jump_tip: "Bugünün başarısız kayıtlarına atla",
    ov_today_digest: "Bugün",
    ov_today_tick_failed: "Senkronizasyon başarısız",
    ov_recent_sync_extra_items: "Tamamlanan {count} öğe",

    // Settings IA, unified proxy, onboarding residency & sync coachmark
    sub_prefs_appearance: "Görünüm",
    sub_sync_records: "Kayıtlar ve Bildirimler",
    sub_logs_settings: "Günlük Ayarları",
    pl_playlist: "Oynatma Listesi",
    app_group_theme: "Tema ve Renk",
    app_group_layout: "Gezinme ve Düzen",
    app_group_display: "Ekran ve Yazı Tipi",
    app_group_motion: "Atmosfer ve Hareket",
    net_proxy_address: "Proxy Adresi",
    net_proxy_address_desc:
        "HTTP/HTTPS istekleri ve mpv için geçerlidir. http://, https:// veya host:port (varsayılan http://) destekler; SOCKS5 desteklenmez. Kapatmak için boş bırakın",
    net_proxy_err_scheme:
        "{scheme}:// proxy protokolü desteklenmiyor — http:// veya https:// kullanın",
    net_proxy_err_invalid:
        "Geçersiz proxy adresi — örn. 127.0.0.1:7890 veya http://127.0.0.1:7890 girin",
    net_proxy_https_notice:
        "https:// proxy sunucusuna TLS ile bağlanır (yerel proxyler genelde http:// kullanır) ve mpv'nin https:// proxy desteği sınırlıdır",
    net_proxy_legacy_split_notice:
        "Eski ayrı HTTP/HTTPS proxy değerleri hâlâ etkin; birleştirmek için Enter'a basın veya Birleştir ve Kaydet'e tıklayın",
    net_proxy_unify_save: "Birleştir ve Kaydet",
    sys_silent_start_disabled_desc:
        "Önce oturum açılışında başlatmayı etkinleştirin — sessiz başlatma yalnızca otomatik başlatmada geçerlidir; elle açılış ana pencereyi gösterir",
    onboarding_residency_title: "Arka Planda Çalışma",
    onboarding_residency_desc:
        "Pencereyi kapatmak Kiseki'yi sistem tepsisine gizler ve arka plan senkronizasyonu sürer.",
    onboarding_sync_notify_note:
        "Senkronizasyon bildirimleri varsayılan olarak yalnızca hatalarda gösterilir — Eşitle › Kayıtlar ve Bildirimler'den değiştirin.",
    sync_coachmark_body:
        "Senkronizasyon bildirimleri varsayılan olarak yalnızca hatalarda gösterilir — Eşitle › Kayıtlar ve Bildirimler'den ayarlayın.",
    sync_coachmark_action: "Ayarlara git",
    sync_coachmark_dismiss: "Anladım",
};
