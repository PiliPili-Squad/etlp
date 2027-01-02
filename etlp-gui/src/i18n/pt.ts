import { zhCN } from "./zh-CN";

export const pt: typeof zhCN = {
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
    ov_recent_sync: "Sincronização recente",
    ov_recent_sync_clear: "Limpar",
    ov_recent_sync_clear_failed: "Failed to clear recent sync history",
    ov_recent_sync_empty: "Nenhuma atividade de sincronização recente",
    ov_recent_sync_completed: "Sincronização concluída",
    ov_recent_sync_backfill: "Preenchimento de histórico",
    ov_recent_sync_already: "Já assistido",
    ov_recent_sync_failed: "Erro de sincronização",
    ov_recent_sync_open_mapping_tip:
        "Abrir o mapeamento de ID do Bangumi para adicionar uma regra",
    ov_recent_sync_multi_bgm: "{count} itens do Bangumi",
    ov_recent_sync_movie: "Filme",
    ov_recent_sync_backfill_eps: "Preenchido {range}",
    ov_recent_sync_plus_eps: "Preenchido {count} ep.",
    sys_notifications: "Notificações",
    sys_sync_notify_mode: "Notificações de resultado de sincronização",
    sys_sync_notify_mode_desc:
        "Controla se notificações da área de trabalho são exibidas para resultados de sincronização do Bangumi / Trakt (agrupadas em no máximo um pop-up por sessão)",
    sys_sync_notify_off: "Desativado",
    sys_sync_notify_failure_only: "Somente falhas",
    sys_sync_notify_all: "Todos os resultados",

    // App
    app_name: "Kiseki",

    // Common
    add: "Adicionar",
    add_placeholder: "Escreva e prima Enter para adicionar",
    open_dir: "Abrir pasta",
    loading: "A carregar configuração…",

    // Overview
    page_overview: "Visão geral",
    ov_service: "Serviço local",
    ov_running: "Em execução",
    ov_stopped: "Parado",
    ov_port: "Porta",
    ov_port_desc: "Endereço de escuta local",
    ov_uptime: "Tempo ativo",
    ov_uptime_desc: "Desde o início do serviço",
    ov_address: "Endereço",
    ov_address_desc: "Apenas localhost",
    ov_config: "Definições",
    ov_config_file: "Ficheiro de configuração",
    ov_config_file_desc: "Visualizar ou abrir num editor externo",
    ov_edit_config: "Editar configuração",
    ov_restart: "Reiniciar serviço",
    ov_restart_desc:
        "Parar o serviço, libertar recursos e reiniciar com a configuração mais recente",
    ov_about: "Sobre",
    ov_about_desc: "Informações da versão e créditos de código aberto",
    ov_view: "Ver",
    ov_start: "Iniciar",
    ov_stop: "Parar",

    // Toasts
    toast_started: "Serviço iniciado na porta {port}",
    toast_stopped: "Serviço parado",
    toast_restarted: "Serviço reiniciado na porta {port}",
    toast_start_failed: "Falha ao iniciar o serviço",
    toast_stop_failed: "Falha ao parar o serviço",
    toast_restart_failed: "Falha ao reiniciar o serviço",
    toast_open_failed: "Falha ao abrir",
    sync_not_configured: "Ainda não configurado — preencha primeiro os campos",

    // Player
    page_player: "Reprodutor",
    pl_type: "Tipo de reprodutor",
    pl_type_desc: "Escolha um reprodutor multimédia local",
    pl_startup: "Opções de arranque",
    pl_fullscreen: "Ecrã inteiro",
    pl_fullscreen_desc: "Iniciar o reprodutor em modo de ecrã inteiro",
    pl_mute: "Iniciar sem som",
    pl_mute_desc: "Iniciar sem som (mpv --mute=yes)",
    pl_pretty_title: "Título elegante",
    pl_pretty_title_desc: "Antepor o nome do servidor ao título da janela do reprodutor",
    pl_kill_start: "Terminar ao arrancar",
    pl_kill_start_desc: "Terminar os processos do reprodutor existentes ao arrancar",
    pl_path: "Caminho do reprodutor",
    pl_path_desc:
        "Opcional; quando definido, inicia este caminho primeiro; se vazio, busca o player selecionado no PATH",
    pl_browse: "Procurar…",
    pl_path_error: "Caminho não encontrado — verifique a entrada",
    pl_path_conflict:
        "Este caminho aponta para {detected}, diferente de {selected} selecionado; este caminho continua tendo prioridade — verifique o tipo ou limpe o caminho",
    pl_path_unrecognized:
        "Nome do executável não reconhecido; este caminho continuará sendo iniciado primeiro com argumentos de {selected}",
    pl_progress_support:
        "Relatório de progresso: mpv / IINA são totalmente suportados — atualizações em direto durante a reprodução, posição de retoma reescrita ao sair, marcação como visto, sincronização com Trakt / Bangumi e rastreio por episódio. Outros reprodutores apenas escrevem a posição final e sincronizam ao sair, sem relatório em direto durante a reprodução; o VLC reproduz toda a temporada de seguida, MPC e dandanplay são de episódio único, e a releitura de posição do PotPlayer é só para Windows",

    // Version prefer
    page_vp: "Preferência de versão",
    vp_priority: "Ordem de prioridade de versões",
    vp_keywords: "Etiquetas de versão",
    vp_keywords_desc:
        "Quando existem múltiplos ficheiros para o mesmo episódio, vence aquele cujo caminho corresponde à etiqueta mais acima nesta lista. Exemplo: «TeamX → GroupA → StreamB» — se as três versões existirem, é escolhido TeamX; senão GroupA; e assim por diante",
    vp_keywords_placeholder: "ex. TeamX, GroupA, StreamB",
    vp_playlist: "Estratégia de versão da lista",
    vp_playlist_desc:
        "Controla como os demais episódios da temporada na lista de reprodução escolhem a versão (o episódio atual permanece inalterado)",
    vp_playlist_follow_only: "Apenas seguir atual",
    vp_playlist_follow_with_prefer: "Seguir + preferência",
    vp_playlist_prefer_only: "Apenas preferência",
    vp_playlist_prefer_only_empty_hint:
        "Nenhuma etiqueta de versão ativa configurada — revertendo temporariamente para seguir a versão atual até você adicionar uma palavra-chave.",
    vp_subtitle: "Preferência de legendas",
    vp_sub_priority: "Prioridade de legendas",
    vp_sub_priority_desc:
        "Corresponder as palavras-chave das faixas de legendas por ordem",
    vp_sub_priority_placeholder: "ex. Simplificado, CHS",
    vp_sub_extract: "Extração de legendas entre versões",
    vp_sub_extract_desc:
        "Extrair legendas de outras versões quando não forem encontradas na atual",
    vp_sub_extract_placeholder: "ex. CHS, Simplificado",
    vp_limits: "Limites da lista de reprodução",
    vp_max_eps: "Máx. de episódios por sessão",
    vp_max_eps_desc:
        "Os episódios são truncados ao atingir este limite; 0 ou vazio significa ilimitado (recomendado: 10–100)",
    vp_filter: "Impressão digital de versão",
    vp_filter_desc:
        "Extrai características de versão do caminho do ficheiro em reprodução como «impressão digital». Apenas os episódios cujos caminhos correspondam exatamente ao mesmo conjunto de características são adicionados à lista de reprodução, fixando toda a temporada à mesma versão. Exemplo: se o regex corresponde a «TeamX» e «1080p» no ficheiro atual, apenas os episódios que contêm ambas as palavras são incluídos (vazio = desativado)",
    vp_filter_placeholder: "ex. |TeamX|1080p|CHS",
    vp_filter_valid: "Regex válida",
    vp_filter_invalid: "Regex inválida",

    // Network
    page_network: "Rede",
    net_proxy_http: "Proxy HTTP",
    net_proxy_https: "Proxy HTTPS",
    net_proxy_socks5: "Proxy SOCKS5",
    net_proxy_desc:
        "Apenas host:port; cole uma URL completa para deteção automática de esquema; vazio para desativar",
    net_proxy_https_desc:
        "Usado para conexões criptografadas (HTTPS); se vazio, recai no proxy HTTP; mesmo formato que HTTP",
    net_proxy_socks5_desc:
        "Roteia todo o tráfego de protocolos; ideal para redes sem túnel HTTP; deixe vazio para desativar",
    net_proxy_enabled: "Ativar proxy",
    net_proxy_enabled_desc:
        "Quando desativado, a URL é mantida mas todas as conexões são diretas; IPs privados (192.168.x, 10.x etc.) são sempre ignorados automaticamente",
    net_skip_tls: "Ignorar verificação TLS",
    net_skip_tls_desc: "Para servidores de mídia autoassinados — inseguro",
    net_redirect: "Deteção de redirecionamentos",
    net_redirect_hosts: "Anfitriões a sondar para redirecionamentos",
    net_redirect_hosts_desc:
        "Os URL de transmissão destes anfitriões são sondados para redirecionamentos 30x antes de serem entregues ao reprodutor (vazio por predefinição)",

    // System
    page_system: "Sistema",
    sys_appearance: "Aspeto",
    sys_theme: "Tema",
    sys_theme_desc: "Claro, escuro ou seguir o sistema",
    sys_lang: "Idioma",
    sys_lang_desc: "Idioma de apresentação da interface",
    sys_theme_system: "Sistema",
    sys_theme_light: "Claro",
    sys_theme_dark: "Escuro",
    sys_lang_system: "Sistema",
    sys_display: "Ecrã",
    sys_font_size: "Tamanho da letra",
    sys_font_size_desc: "Ajustar o tamanho do texto da interface",
    sys_zoom: "Escala da interface",
    sys_zoom_desc: "Zoom global HiDPI / alta resolução — DPR atual: {dpr}",
    sys_font: "Tipo de letra da interface",
    sys_font_desc: "Escolher o tipo de letra da interface",
    sys_font_default: "Predefinido (system-ui)",
    sys_startup: "Arranque",
    sys_autostart: "Iniciar ao iniciar sessão",
    sys_autostart_desc: "Iniciar a aplicação automaticamente após iniciar sessão",
    sys_silent_start: "Arranque silencioso",
    sys_silent_start_desc:
        "Iniciar oculto na bandeja ao entrar; aberturas manuais sempre exibem a janela principal",
    sys_service: "Local Service",
    sys_listen_port: "Listen Port",
    sys_listen_port_desc:
        "Port used by the browser userscript to reach the local service. Changing it restarts the service automatically and must match the userscript port.",
    sys_listen_port_invalid: "Port must be between 1 and 65535; corrected automatically",
    sys_logs_title: "Registos",
    sys_log_level: "Nível de registo",
    sys_log_level_desc:
        "Defina como Debug para uma saída mais detalhada na resolução de problemas",
    sys_log_max_size: "Tamanho máx. do registo (MB)",
    sys_log_max_size_desc:
        "Rodar para um novo ficheiro quando o atual exceder este tamanho (20–200 MB)",
    sys_log_max_size_capped: "Limitado ao máximo de 200 MB",
    sys_log_max_size_floored: "Aumentado para o mínimo de 20 MB",
    sys_log_max_files: "Máx. de ficheiros de registo",
    sys_log_max_files_desc:
        "Número de ficheiros de registo rodados a manter (1–14); o mais antigo é removido",
    sys_log_max_files_capped: "Limitado ao máximo de 14 ficheiros",
    sys_log_mask: "Mascarar tokens sensíveis",
    sys_log_mask_desc:
        "Substituir o texto sensível nos registos por marcadores de posição",
    sys_cache: "Cache",
    sys_cache_size: "Tamanho atual da cache",
    sys_cache_size_desc: "Espaço em disco usado pelos registos e outra cache de execução",
    sys_cache_clear: "Limpar cache",
    sys_cache_clear_desc:
        "Esvaziar os ficheiros de registo para libertar espaço em disco",
    cache_confirm_title: "Limpar cache",
    cache_confirm_message:
        "O serviço tem de ser parado antes de limpar a cache, caso contrário os registos a serem escritos podem ficar inconsistentes. Confirma que o serviço está parado e prossegue?",
    cache_confirm_ok: "Limpar",
    cache_confirm_cancel: "Cancelar",
    cache_stop_first: "Pare o serviço antes de limpar a cache",
    cache_cleared: "Cache limpa, libertados {size}",
    sys_general: "Geral",
    sys_about: "Sobre",
    sys_about_desc: "Informações da versão e créditos de código aberto",
    sys_download: "Transferências",
    sys_speed_limit: "Limite de velocidade (MiB/s)",
    sys_speed_limit_desc:
        "Limita a largura de banda usada por transferências e cache de pré-carregamento (MiB/s); 0 = ilimitado",
    sys_download_note:
        "O pré-carregamento e o modo de transferência são acionados pelos comandos do userscript do navegador, não alternados aqui: «colocar em cache durante a reprodução» do script é o pré-carregamento e «só transferir» é o modo de transferência; o modo de transferência também requer que a conta do seu servidor multimédia permita transferências de recursos",
    sys_trakt: "Scrobbling do Trakt.tv",
    sys_trakt_sync_note:
        "Quando a reprodução termina, a sua visualização é sincronizada automaticamente com o Trakt: atingir cerca de 80 % ou mais marca o episódio como visto, abaixo disso permanece sem marca; outros episódios da mesma temporada que já concluiu no seu servidor multimédia também são marcados, sem duplicar os já existentes. Abaixo de 80 %, a sua posição é memorizada para retomar mais tarde, e o episódio seguinte aparece em «Continuar a ver»; rever o mesmo episódio regista-o novamente — se é permitido um curto intervalo é controlado pelo interruptor «permitir duplicados» abaixo.",
    sys_trakt_enabled: "Ativar sincronização do Trakt",
    sys_trakt_enabled_desc:
        "Quando desligado, nenhum dado de visualização é sincronizado com o Trakt",
    sys_trakt_setup_copy_failed: "Falha ao copiar — selecione e copie manualmente",
    sys_trakt_id: "Client ID",
    sys_trakt_id_desc:
        "Opcional: deixe vazio para usar o login integrado do Kiseki; preencha apenas se usar a sua própria app Trakt",
    sys_trakt_id_placeholder: "Opcional: Client ID da sua própria app Trakt",
    sys_trakt_secret: "Client Secret",
    sys_trakt_secret_desc:
        "Opcional: apenas para a sua própria app Trakt confidencial; deixe vazio para o login por código de dispositivo sem chave",
    sys_trakt_secret_placeholder: "Opcional: Client Secret da sua própria app",
    sys_trakt_host: "Ativar anfitrião",
    sys_trakt_host_desc:
        "Palavras-chave de anfitrião separadas por vírgulas, vazio para desativar；ex. emby.local, 192.168.1",
    sys_trakt_host_placeholder: "ex. localhost, 192.168., emby.example.com",
    sys_trakt_dup: "Permitir marcação duplicada",
    sys_trakt_dup_desc:
        "Se ativado, cada conclusão volta a marcar o mesmo episódio/filme; se desativado, aplica-se a desduplicação limitada: o mesmo item terminado novamente dentro da janela de limitação definida abaixo é marcado apenas uma vez (os episódios anteriores preenchidos são sempre desduplicados)",
    sys_trakt_dup_throttle: "Limitação de marcação duplicada (segundos)",
    sys_trakt_dup_throttle_desc:
        "Eficaz quando «Permitir marcação duplicada» está desativado: o mesmo item terminado novamente dentro destes segundos é registado apenas uma vez. Mínimo 120 s",
    sys_bangumi: "Rastreio do Bangumi.tv",
    sys_bangumi_sync_note:
        "Quando a reprodução termina, a sua visualização é sincronizada automaticamente com o Bangumi: atingir ≥ 80 % marca o episódio atual como visto, abaixo disso permanece sem marca; outros episódios da mesma temporada já concluídos no servidor multimédia também são adicionados, sem duplicar os existentes. Se não houver nada a marcar (< 80 % e sem histórico), a obra é definida como «a ver» apenas se a duração de reprodução efetiva for ≥ 20 segundos, caso contrário é ignorada para evitar adições acidentais.",
    sys_bangumi_enabled: "Ativar sincronização do Bangumi",
    sys_bangumi_enabled_desc:
        "Quando desligado, nenhum dado de visualização é sincronizado com o Bangumi",
    sys_bangumi_host: "Ativar anfitrião",
    sys_bangumi_host_desc:
        "Palavras-chave de anfitrião separadas por vírgulas, vazio para desativar；ex. emby.local, 192.168.1",
    sys_bangumi_host_placeholder: "ex. localhost, 192.168., emby.example.com",
    sys_bangumi_user: "Nome de utilizador / UID",
    sys_bangumi_user_desc:
        "Nome de utilizador do bgm.tv ou os dígitos em bgm.tv/user/123456",
    sys_bangumi_user_placeholder: "ex. 123456",
    sys_bangumi_token: "Token de acesso",
    sys_bangumi_token_desc:
        "Gerado em next.bgm.tv/demo/access-token — deixe vazio para desativar",
    sys_bangumi_token_placeholder: "Deixe vazio para desativar o Bangumi",
    sys_bangumi_private: "Coleção privada",
    sys_bangumi_private_desc:
        "Ocultar as entradas recém-sincronizadas do seu perfil público",
    sys_bangumi_genres: "Filtro de géneros",
    sys_bangumi_genres_desc:
        "Regex comparada com os géneros da série; só as séries correspondentes são sincronizadas",
    sys_bangumi_genres_placeholder: "动画|anime",
    sys_bangumi_map: "Mapeamento de ID",
    sys_bangumi_map_desc:
        "Fixar uma série ou filme tmdb/imdb/tvdb a um assunto exato do Bangumi; tem prioridade máxima. Três formatos de temporada: temporada completa (S4), intervalo de episódios fechado (S5E1~S5E50, apenas episódios 1–50), intervalo aberto (S5E51++, a partir do episódio 51). E±N à direita desloca o índice do episódio local para o número de ordenação do Bangumi. Exemplos: tmdb:10000|type:tv|S4 -> bgm:20000|E+59; tmdb:10000|type:tv|S5E1~S5E50 -> bgm:20001; tmdb:10000|type:tv|S5E51++ -> bgm:20002; tmdb:10001|type:movie -> bgm:30000. Sem type, é inferido a partir da temporada (uma temporada significa TV, caso contrário filme)",
    map_placeholder: "tmdb:10000|type:tv|S4 -> bgm:20000|E+59",
    map_check: "Verificar e adicionar",
    map_remove: "Remover",
    map_copy: "Copiar",
    map_group_add: "Novo grupo",
    map_group_name_placeholder: "Nome do grupo",
    map_group_add_confirm: "Criar",
    map_group_delete: "Remover grupo",
    map_group_delete_confirm: "Remover o grupo «{name}» e todos os seus mapeamentos?",
    map_item_delete_title: "Remover mapeamento",
    map_item_delete_confirm: "Remover esta entrada?\n{entry}",
    map_group_default_label: "Predefinição",
    map_export: "Exportar",
    map_export_done: "Mapeamentos exportados",
    map_import: "Importar",
    map_import_prefer: "Preferir importado (substituir conflitos locais)",
    map_import_done: "Importação concluída: adicionados {added}, substituídos {replaced}",
    map_import_url: "Importar de URL",
    map_import_url_placeholder: "https://example.com/bangumi_map.json",
    map_import_url_confirm: "Importar",
    cfg_backup_busy: "A fazer cópia de segurança…",
    cfg_importing: "A importar…",
    bgm_auto_mark_subject_watched: "Marcar como visto automaticamente",
    bgm_auto_mark_subject_watched_desc:
        "Marca automaticamente toda a entrada como vista quando todos os seus episódios principais estiverem marcados como vistos",
    bgm_history_follow_media_server: "Histórico segue o servidor de mídia",
    bgm_history_follow_media_server_desc:
        "Quando uma temporada do servidor de mídia corresponde a várias coleções do Bangumi, também são preenchidas as coleções anteriores que o servidor marca como reproduzidas. Quando desativado, apenas a coleção do episódio em exibição é preenchida.",
    bgm_mark_watching: "Marcar como a ver",
    bgm_mark_watching_desc:
        "Ativado: uma visualização parcial marca a obra como a ver. Desativado: o estado só é atualizado após a conclusão de um episódio.",
    map_err_empty: "Introduza um mapeamento",
    map_err_format: "Mal formado — esperado «LHS -> RHS»",
    map_err_provider: "Origem desconhecida; só tmdb / imdb / tvdb são suportados",
    map_err_provider_id: "ID incorreto (tmdb/tvdb numérico, imdb começa por tt)",
    map_err_type: "type tem de ser tv ou movie",
    map_err_season: "Temporada incorreta; esperado um inteiro positivo como S4",
    map_err_ep_range:
        "Intervalo de episódios inválido; use S5E106~S5E157 (fechado) ou S5E158++ (aberto); o início não pode ser maior que o fim",
    map_err_subject: "ID de assunto do Bangumi incorreto; esperado um inteiro positivo",
    map_err_offset: "Desvio de episódio incorreto; esperado um inteiro como E+59 ou E-3",
    map_err_movie_season: "Um filme não pode ter desvio de temporada ou episódio",
    map_err_duplicate: "Já existe um mapeamento idêntico",
    sync_refresh: "Atualizar autorização",
    sync_refreshing: "A atualizar…",
    sync_authorize_opened: "Página de autorização aberta — conclua-a no seu navegador",
    sync_auth_valid: "A autorização é válida",
    sync_start_service_first: "Inicie primeiro o serviço",
    sync_refresh_confirm_title: "Atualizar autorização",
    sync_refresh_confirm_message:
        "Atualizar a autorização manualmente agora? Se o token atual for inválido, a página de autorização abrirá no seu navegador.",
    sync_refresh_confirm_ok: "Atualizar",
    sync_test: "Verificar autorização",
    sync_test_desc: "Verificar se as credenciais atuais funcionam",
    sync_testing: "A verificar…",
    sync_test_ok: "A autorização funciona",
    sync_test_fail:
        "Falha na autorização — a configuração pode estar errada ou ainda não autorizada. Clique em «Atualizar autorização» no canto superior direito.",
    sync_incomplete:
        "Configuração incompleta — preencha os campos obrigatórios antes de verificar",

    // Config tab (config file + backup / restore / reset / update)
    page_config: "Configuração",
    cfg_file_title: "Ficheiro de configuração",
    cfg_backup_title: "Cópia de segurança e restauro",
    cfg_backup_now: "Fazer cópia agora",
    cfg_backup_now_desc: "Empacotar a configuração atual numa cópia zip com data e hora",
    cfg_backup_done: "Configuração copiada",
    cfg_backup_list: "Cópias de segurança",
    cfg_backup_list_desc: "São mantidas até 5 cópias — {count} agora",
    cfg_backup_empty: "Ainda sem cópias de segurança",
    cfg_view: "Ver",
    cfg_restore: "Restaurar",
    cfg_delete: "Eliminar",
    cfg_import: "Importar cópia",
    cfg_import_desc:
        "Importar e restaurar a configuração a partir de um ficheiro zip externo",
    cfg_restore_done: "Configuração restaurada",
    cfg_restore_confirm_title: "Restaurar configuração",
    cfg_restore_confirm_message:
        "Substituir a configuração atual pela cópia «{name}»? Isto não pode ser anulado.",
    cfg_import_confirm_title: "Importar e restaurar configuração",
    cfg_import_confirm_message:
        "Importar esta cópia e substituir a configuração atual? Isto não pode ser anulado.",
    cfg_delete_confirm_title: "Eliminar cópia de segurança",
    cfg_delete_confirm_message: "Eliminar a cópia «{name}»?",
    cfg_reset_title: "Repor",
    cfg_reset: "Repor predefinições",
    cfg_reset_desc: "Restaurar todas as definições para os valores predefinidos",
    cfg_reset_done: "Configuração reposta para as predefinições",
    cfg_reset_confirm_title: "Repor configuração",
    cfg_reset_confirm_message:
        "Repor a configuração predefinida? A configuração atual será substituída — isto não pode ser anulado.",
    cfg_update_title: "Atualização",
    cfg_update_auto: "Procurar atualizações automaticamente",
    cfg_update_auto_desc:
        "Procurar novas versões no GitHub ao arrancar e mostrar uma dica na visão geral",
    cfg_update_check: "Procurar agora",
    cfg_update_check_desc: "Procurar agora no GitHub uma versão mais recente",
    cfg_update_checking: "A procurar…",
    cfg_update_check_failed:
        "Não foi possível procurar atualizações. Tente novamente mais tarde.",
    cfg_update_available: "Nova versão v{version} encontrada",
    cfg_update_latest: "Está na versão mais recente v{version}",
    cfg_update_current_ver: "Versão atual",
    cfg_update_latest_ver: "Versão mais recente",
    cfg_update_up_to_date: "Atualizado",
    cfg_update_install: "Baixar e instalar",

    // Update banner (overview)
    ov_update_available: "Nova versão v{version} disponível",
    ov_update_action: "Instalar atualização",
    ov_update_dismiss: "Ignorar esta versão",
    ov_update_downloading: "Baixando atualização…",
    ov_update_failed: "Falha na atualização",
    ov_update_rate_limited:
        "Limite de solicitações do GitHub atingido. Tente novamente mais tarde ou troque o nó de rede.",
    ov_update_checksum_mismatch:
        "Falha na verificação de integridade do pacote (SHA-256 incompatível). Instalação cancelada; tente novamente.",
    ov_update_extracting: "Extraindo atualização…",
    ov_update_installing: "Instalando a nova versão…",
    sys_privacy: "Privacidade",
    sys_no_progress: "Desativar relatório de progresso em tempo real",
    sys_no_progress_desc:
        "Sem heartbeats de progresso para Emby/Jellyfin durante a reprodução; ao sair, a posição final é informada se estiver abaixo do limite de conclusão, caso contrário o item é marcado como visto",
    sys_brand_logo: "Mostrar área da marca",
    sys_brand_logo_desc:
        "Oculta o nome da marca ao lado do ícone Kiseki na barra superior; o ícone continua a ser o botão do serviço local",
    sys_brand_name: "Nome da marca",
    sys_brand_name_desc:
        "Deixe vazio para usar automaticamente o nome localizado integrado",
    sys_app_icon: "Ícone personalizado",
    sys_app_icon_desc:
        "Escolha uma imagem PNG para o ícone da marca na janela; resolução mínima 512x512",
    sys_app_icon_choose: "Escolher imagem",
    sys_app_icon_reset: "Repor",
    sys_app_icon_saved: "Ícone atualizado",
    sys_app_icon_reset_done: "Ícone predefinido restaurado",
    sys_app_icon_too_small:
        "A resolução da imagem é demasiado baixa ({size}); é necessário pelo menos 512x512",
    sys_app_icon_invalid: "Escolha uma imagem PNG válida",
    sys_ui_style: "Estilo visual",
    sys_ui_style_desc:
        "Estilo da marca Kiseki (as 12 paletas antigas continuam disponíveis)",
    sys_ui_style_classic: "Obsidian",
    sys_ui_style_charcoal: "Charcoal",
    sys_ui_style_slate: "Slate",
    sys_live_backdrop: "Desfoque do fundo em tempo real",
    sys_live_backdrop_desc:
        "Desativado usa material estático para manter o deslocamento estável; ativado desfoca realmente o conteúdo atrás da janela e exige mais desempenho",
    sys_material_blur: "Desfoque do fundo",
    sys_material_blur_desc:
        "Ajusta o raio de desfoque do material; valores mais altos desfocam mais o conteúdo por baixo",
    sys_center_nav: "Centrar barra lateral",
    sys_center_nav_desc:
        "Centrar verticalmente os separadores da barra lateral como grupo",

    // Log levels
    log_error: "Error — apenas falhas",
    log_warn: "Warn — condições anómalas",
    log_info: "Info — predefinido, funcionamento diário",
    log_debug: "Debug — resolução de problemas",
    log_trace: "Trace — detalhe completo",

    // Logs page
    page_logs: "Registos",
    logs_app: "Registo da app",
    logs_mpv: "Registo do mpv",
    logs_filter: "Filtrar…",
    logs_clear: "Limpar",
    logs_clear_confirm: "Confirmar?",
    logs_clearing: "A limpar…",
    logs_bottom: "↓ Fundo",
    logs_empty: "À espera da saída do registo…",
    logs_no_mpv:
        "Nenhum registo do mpv encontrado — clique em «Escolher registo do mpv» para carregar um",
    logs_lines: "linhas",
    logs_loading_older: "A carregar registos mais antigos…",
    logs_scroll_older: "Desloque para cima para carregar registos mais antigos",
    logs_open_folder: "Abrir pasta de registos",
    logs_pick_mpv: "Escolher registo do mpv",
    logs_reset_mpv: "Repor predefinição",
    logs_reset_mpv_title: "Voltar ao registo do mpv predefinido na pasta de registos",
    logs_anon: "Anónimo",
    logs_anon_title:
        "Ocultar ID do dispositivo, tokens, IP, ID de utilizador, anfitrião do URL e nomes de utilizador do Bangumi / Trakt apenas na vista, útil para partilhar capturas de ecrã; o ficheiro de registo não é alterado — a censura do ficheiro continua a seguir o interruptor «Texto sensível»",

    // About modal
    about_thanks: "Créditos",
    about_thanks_desc: "pela inspiração inesgotável",
    about_version_label: "Versão",

    // Autostart toasts
    autostart_on: "Arranque ao iniciar sessão ativado",
    autostart_off: "Arranque ao iniciar sessão desativado",

    // Font size options
    font_12: "12px (compacto)",
    font_13: "13px (predefinido)",
    font_14: "14px (confortável)",
    font_15: "15px (grande)",
    font_16: "16px (muito grande)",

    // Download
    page_download: "Downloads",
    dl_folder: "Pasta de downloads",
    dl_folder_desc: "Deixar vazio para usar a pasta predefinida do sistema",
    dl_browse: "Procurar…",
    dl_placeholder: "",
    dl_path_error: "O caminho não existe, verifique a entrada",

    // Bangumi duplicate throttle
    sys_bangumi_dup: "Permitir marcações duplicadas",
    sys_bangumi_dup_desc:
        "Quando ativado, remarca o mesmo episódio/filme cada vez que você terminar de assistir; quando desativado, a deduplicação com limitação é ativada: o mesmo item é marcado apenas uma vez dentro da janela de limitação definida abaixo",
    sys_bangumi_dup_throttle: "Tempo de limitação de marcações duplicadas (segundos)",
    sys_bangumi_dup_throttle_desc:
        "Ativo quando Permitir marcações duplicadas está desativado: o mesmo item é registrado no máximo uma vez neste número de segundos; mínimo 120 segundos",

    // TMDB
    sys_tmdb: "Integração TMDB",
    sys_tmdb_key: "Chave API",
    sys_tmdb_key_desc:
        "Chave API do TMDB para buscar metadados ausentes do servidor de mídia durante a sincronização.",
    sys_tmdb_api_link: "Criar uma chave API",
    sys_tmdb_key_placeholder: "",

    // ── Brand refresh (v7) — English fallback ────────────────────────────────
    nav_top_overview: "Início",
    nav_top_play: "Play",
    nav_top_sync: "Sync",
    nav_top_logs: "Logs",
    nav_top_prefs: "Prefs",
    sub_player: "Player",
    sub_version_prefer: "Versão e legendas",
    sub_bangumi: "Bangumi",
    sub_trakt: "Trakt",
    sub_logs_app: "Kiseki Log",
    sub_logs_mpv: "mpv Log",
    sub_prefs_system: "Sistema",
    sub_prefs_network: "Rede e downloads",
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
    sys_timeline_interaction: "Interação dos nós da linha do tempo",
    sys_timeline_node_action: "Ação ao clicar no nó da linha do tempo",
    sys_timeline_node_action_desc:
        "Por padrão, abre a página do item no servidor de mídia sem salvar credenciais; ao alternar para reprodução direta, as credenciais de sessão serão salvas localmente com segurança nas próximas reproduções do Emby / Jellyfin no navegador.",
    sys_timeline_action_open_web: "Abrir página de mídia",
    sys_timeline_action_direct_play: "Abrir player diretamente",
    sys_timeline_episode_target: "Episódio de destino",
    sys_timeline_episode_target_desc:
        "Define o episódio de destino e o ponto de retomada estritamente pelo estado de reprodução em tempo real do servidor de mídia.",
    sys_timeline_target_exact: "Episódio exato registrado",
    sys_timeline_target_next_unwatched: "Próximo episódio não assistido da temporada",
    sys_clear_sessions: "Limpar sessões de mídia salvas",
    sys_clear_sessions_desc:
        "{count} sessão(ões) de servidor de mídia salva(s) neste dispositivo",
    sys_clear_sessions_empty: "0 sessões de servidor de mídia salvas neste dispositivo",
    sys_clear_sessions_btn: "Limpar",
    sys_clear_sessions_done: "{count} sessão(ões) de mídia salva(s) removida(s)",
    sys_clear_sessions_failed: "Falha ao limpar as sessões de mídia salvas",
    sys_reopen_onboarding: "Reopen Setup Guide",
    sys_reopen_onboarding_desc:
        "Walk through the 3 steps again: local player, browser userscript and optional sync",
    sys_reopen_onboarding_action: "Open",
    net_proxy_section: "Proxy",
    net_download_section: "Download & Preload",
    ov_day_today: "Today",
    ov_day_yesterday: "Yesterday",
    ov_day_unknown: "Data desconhecida",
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
    ov_home_facade_records_sub: "Depois do pano cair, este instante fica.",
    ov_home_timeline_lift: "Ver Timeline",
    ov_home_curtain_pull: "Mostrar mostrador",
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
    ov_node_direct_play_tip: "Clique para reproduzir diretamente",
    ov_node_direct_play_tip_with_web:
        "Clique para reproduzir diretamente · Ctrl+clique ou botão do meio para abrir a página",
    ov_node_open_web_btn: "Abrir página do item em {server}",
    ov_replay_starting: "Iniciando player: {title}",
    ov_replay_err_401_opened:
        "Login no servidor de mídia expirado — sessão local limpa e página do item aberta.",
    ov_replay_err_401: "Login no servidor de mídia expirado — sessão local limpa.",
    ov_replay_err_403_opened:
        "Acesso negado pelo servidor de mídia (limite de simultaneidade, permissão ou política) — página aberta para verificação.",
    ov_replay_err_403:
        "Acesso negado pelo servidor de mídia (limite de simultaneidade, permissão ou política).",
    ov_replay_err_player_missing:
        "Player local configurado não encontrado — verifique o caminho do player em Configurações.",
    ov_replay_err_offline:
        "O serviço local está offline — inicie o serviço antes da reprodução direta.",
    ov_replay_err_404: "Item não encontrado no servidor de mídia (404).",
    ov_replay_err_no_sources: "O servidor de mídia não retornou fontes reproduzíveis.",
    ov_replay_err_redirect: "Falha ao resolver a URL de redirecionamento do stream.",
    ov_replay_err_429:
        "O servidor de mídia limitou a solicitação (429) — tente novamente em breve.",
    ov_replay_err_5xx:
        "O servidor de mídia retornou um erro interno (5xx) — tente novamente em breve.",
    ov_replay_err_timeout:
        "Tempo esgotado ao contatar o servidor de mídia (10s) — verifique a conexão e tente novamente.",
    ov_replay_err_network:
        "Não foi possível alcançar o servidor de mídia — verifique a rede e o status do servidor.",
    ov_pb_failed_toast: "Falha ao iniciar o player: {title}",
    ov_unmatched_short: "Unmatched",
    ov_search_in_bgm: "Search “{title}” on Bangumi",
    logs_latest: "↓ Latest",

    // Navigation shell, timeline polish & appearance options
    sys_nav_layout: "Layout de navegação",
    sys_nav_layout_desc:
        "Use a barra superior por padrão ou alterne para uma barra lateral recolhível",
    sys_nav_layout_topbar: "Barra superior",
    sys_nav_layout_console: "Barra lateral",
    sys_platform_columns: "Colunas de plataforma",
    sys_platform_columns_desc:
        "Fluxo compacto em linha por padrão, ou colunas fixas alinhadas por Bangumi / Trakt",
    sys_platform_columns_compact: "Compacto",
    sys_platform_columns_equal: "Colunas iguais",
    sys_air_depth: "Profundidade do ar",
    sys_air_depth_desc: "Destaque superior neutro e ambiente inferior tênue",
    side_collapse: "Recolher barra lateral",
    side_expand: "Expandir barra lateral",
    ov_day_meta: "{date} · {count} itens",
    ov_day_count: "{count} itens",
    ov_day_fail_count: "{count} com falha",
    ov_day_fail_jump_tip: "Ir para os registros com falha de hoje",
    ov_today_digest: "Hoje",
    ov_today_tick_failed: "Falha na sincronização",
    ov_recent_sync_extra_items: "Preenchidos {count} itens",

    // Settings IA, unified proxy, onboarding residency & sync coachmark
    sub_prefs_appearance: "Aparência",
    sub_sync_records: "Registros e notificações",
    sub_logs_settings: "Configurações de log",
    pl_playlist: "Lista de reprodução",
    app_group_theme: "Tema e cores",
    app_group_layout: "Navegação e layout",
    app_group_display: "Exibição e tipografia",
    app_group_motion: "Atmosfera e movimento",
    net_proxy_address: "Endereço do proxy",
    net_proxy_address_desc:
        "Aplica-se a requisições HTTP/HTTPS e ao mpv. Aceita http://, https:// ou host:port (padrão http://); SOCKS5 não é suportado. Deixe em branco para desativar",
    net_proxy_err_scheme:
        "O esquema {scheme}:// não é suportado — use http:// ou https://",
    net_proxy_err_invalid:
        "Endereço de proxy inválido — informe p. ex. 127.0.0.1:7890 ou http://127.0.0.1:7890",
    net_proxy_https_notice:
        "https:// conecta ao próprio servidor proxy via TLS (proxies locais costumam usar http://), e o mpv tem suporte limitado para proxies https://",
    net_proxy_legacy_split_notice:
        "Valores HTTP/HTTPS separados de versão anterior continuam ativos; pressione Enter ou clique em Unificar e salvar",
    net_proxy_unify_save: "Unificar e salvar",
    sys_silent_start_disabled_desc:
        "Ative primeiro a inicialização automática — o início silencioso só vale no login; aberturas manuais continuam exibindo a janela principal",
    onboarding_residency_title: "Em segundo plano",
    onboarding_residency_desc:
        "Fechar a janela oculta o Kiseki na bandeja para manter a sincronização ativa.",
    onboarding_sync_notify_note:
        "As notificações de sincronização avisam apenas falhas por padrão — ajuste em Sync › Registros e notificações.",
    sync_coachmark_body:
        "As notificações de sincronização avisam apenas falhas por padrão — ajuste em Sync › Registros e notificações.",
    sync_coachmark_action: "Ver ajustes",
    sync_coachmark_dismiss: "Entendi",
};
