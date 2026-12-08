<?php
// The PHP baseline's effective settings, served by the same development server with the same flags as index.php,
// so that what the apparatus records is what the measured process runs with: PHP's own settings and those of a
// connection crud.php opens (crud_bench.py compares them across the implementations before it measures).
declare(strict_types=1);

require __DIR__ . '/crud.php';

$db = connect(database_file());
$out = ['implementation' => 'php', 'php' => PHP_VERSION, 'sapi' => PHP_SAPI,
        'sqlite_version' => $db->query('SELECT sqlite_version()')->fetchColumn()];
foreach (['synchronous', 'journal_mode', 'wal_autocheckpoint', 'cache_size', 'page_size', 'busy_timeout', 'foreign_keys',
          'trusted_schema', 'cell_size_check', 'temp_store', 'mmap_size'] as $pragma) {
    $v = $db->query('PRAGMA ' . $pragma)->fetchColumn();
    $out[$pragma] = is_numeric($v) ? (int) $v : $v;
}
$out['compile_options'] = $db->query('PRAGMA compile_options')->fetchAll(PDO::FETCH_COLUMN);
$status = function_exists('opcache_get_status') ? opcache_get_status(false) : false;
$out['opcache_enabled'] = is_array($status) && !empty($status['opcache_enabled']);
$out['jit_enabled'] = is_array($status) && !empty($status['jit']['enabled']);
foreach (['opcache.enable_cli', 'opcache.jit', 'opcache.validate_timestamps', 'output_buffering', 'implicit_flush',
          'display_errors', 'log_errors', 'expose_php', 'zend.assertions', 'memory_limit'] as $ini) {
    $out['ini'][$ini] = ini_get($ini);
}
$out['php_ini_loaded'] = php_ini_loaded_file();
$out['extensions'] = get_loaded_extensions();
sort($out['extensions']);
$out['server_workers'] = getenv('PHP_CLI_SERVER_WORKERS');
header('Content-Type: application/json');
echo json_encode($out, JSON_UNESCAPED_SLASHES);
