<?php
// The PHP development baseline of the v1.0 CRUD service (PROG-NFR-08; benchmarks/PREREGISTRATION-v1.0.md): plain
// PHP with PDO SQLite, no framework, served by PHP's built-in development server with every setting given on its
// command line and no php.ini (crud_bench.py's `PHP_FLAGS`):
//
//   php -n -q -d extension=pdo_sqlite -d extension=sysvsem -d extension=sysvshm -d opcache.enable_cli=1 ... \
//       -S 127.0.0.1:$APP__PORT index.php
//
// This file is the service's logic; index.php serves one request with it, probe.php reports the effective settings
// and metrics.php writes the metrics when the server has stopped. It answers benchmarks/crud/fortis's requests with
// the same statuses, bodies and records, runs the same statements (each request opens its own connection with the
// data kit's settings and `synchronous` FULL, the effective setting of Fortis's SQLite), checks every stored row it
// reads against the model's refinements, and keeps the host's metrics across requests in a registry the server's
// requests share. It reads the Fortis service's variables: APP__API_KEY (required), APP__DATABASE_PATH (crud.db)
// under FORTIS_DEV_ROOT (the working directory), FORTIS_METRICS_FILE (where metrics.php writes the metrics). The
// development server runs the script once per request, so a missing database file is created here, with its table,
// before the request is served.
declare(strict_types=1);

const CREATE_TABLE = 'CREATE TABLE IF NOT EXISTS "items" ("id" INTEGER NOT NULL PRIMARY KEY, "name" TEXT NOT NULL, "stock" INTEGER NOT NULL) STRICT';
const FIND = 'SELECT "id" AS "id", "name" AS "name", "stock" AS "stock" FROM "items" WHERE "id" = ? ORDER BY "id" LIMIT 1';
const COUNT = 'SELECT COUNT(*) AS "count" FROM (SELECT "id" FROM "items" ORDER BY "id" LIMIT ?)';
const CREATE = 'INSERT INTO "items" ("name", "stock") VALUES (?, ?) RETURNING "id" AS "id", "name" AS "name", "stock" AS "stock"';
const SAVE = 'UPDATE "items" SET "name" = ?, "stock" = ? WHERE "id" = ?';
const DELETE = 'DELETE FROM "items" WHERE "id" = ?';
const JSON_OUT = JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_LINE_TERMINATORS;
const TITLES = [401 => 'Unauthorized', 404 => 'Not Found', 405 => 'Method Not Allowed', 409 => 'Conflict',
                422 => 'Unprocessable Content', 500 => 'Internal Server Error', 503 => 'Service Unavailable'];

/** The bytes of the shared registry's segment (it holds a few kilobytes). */
const SHARED_BYTES = 1 << 20;

/** The System V key of the registry a server's requests share: one per metrics file, so one per server. */
function shared_key(string $file): int
{
    return (crc32('fortis-crud-metrics:' . $file) & 0x7fffffff) ?: 1;
}

/**
 * The host's request metrics and the data kit's database-operation histogram, with the same families, labels and
 * buckets, kept across requests as the host keeps them. PHP's development server keeps nothing between requests, so
 * the registry lives in a System V shared-memory segment (PHP's own sysvshm and sysvsem extensions, loaded on the
 * command line), named by the metrics file and guarded by its semaphore, as a PHP programmer keeps a registry the
 * requests of one server share without installing an extension. A request's in-flight increment is written when it
 * starts; its count, duration, failure and database operations, gathered while it runs, are written in one locked
 * update when it finishes. metrics.php writes the registry as the host's exposition when the server has stopped.
 */
final class Metrics
{
    const BUCKETS = [5000000, 10000000, 25000000, 50000000, 100000000, 250000000, 500000000, 1000000000, 2500000000,
                     5000000000, 10000000000];
    const CLIENT_BUCKETS = [1000000, 5000000, 10000000, 50000000, 100000000, 500000000, 1000000000, 5000000000,
                            10000000000];
    const METHODS = ['GET' => 1, 'HEAD' => 1, 'POST' => 1, 'PUT' => 1, 'PATCH' => 1, 'DELETE' => 1, 'OPTIONS' => 1];

    /** This request's updates, until it finishes: the same shape as the shared registry. */
    public array $pending = ['requests' => [], 'durations' => [], 'in_flight' => [], 'failures' => [], 'database' => []];

    public function started(string $route): void
    {
        self::update(function (array $r) use ($route): array {
            $r['in_flight'][$route] = ($r['in_flight'][$route] ?? 0) + 1;
            return $r;
        });
    }

    public function finished(string $method, string $route, int $status, int $ns, ?string $failure): void
    {
        $method = isset(self::METHODS[$method]) ? $method : 'other';
        $p = &$this->pending;
        $key = $method . "\0" . $route . "\0" . $status;
        $p['requests'][$key] = ($p['requests'][$key] ?? 0) + 1;
        self::observe($p['durations'][$method . "\0" . $route], self::BUCKETS, $ns);
        if ($failure !== null) {
            $key = $route . "\0" . $failure;
            $p['failures'][$key] = ($p['failures'][$key] ?? 0) + 1;
        }
        $p['in_flight'][$route] = ($p['in_flight'][$route] ?? 0) - 1;
        $mine = $p;
        $p = ['requests' => [], 'durations' => [], 'in_flight' => [], 'failures' => [], 'database' => []];
        self::update(fn (array $r): array => self::merge($r, $mine));
    }

    public function db(string $operation, string $collection, int $ns): void
    {
        self::observe($this->pending['database'][$operation . "\0" . $collection], self::CLIENT_BUCKETS, $ns);
    }

    /** Adds the counts and histograms of `$add` into `$into`. */
    public static function merge(array $into, array $add): array
    {
        foreach (['requests', 'in_flight', 'failures'] as $family) {
            foreach ($add[$family] ?? [] as $k => $n) {
                $into[$family][$k] = max(0, ($into[$family][$k] ?? 0) + $n);
            }
        }
        foreach (['durations', 'database'] as $family) {
            foreach ($add[$family] ?? [] as $k => $h) {
                $mine = $into[$family][$k] ?? ['buckets' => array_fill(0, count($h['buckets']), 0), 'count' => 0, 'sum' => 0];
                foreach ($h['buckets'] as $i => $n) {
                    $mine['buckets'][$i] += $n;
                }
                $mine['count'] += $h['count'];
                $mine['sum'] += $h['sum'];
                $into[$family][$k] = $mine;
            }
        }
        return $into;
    }

    /** Applies `$change` to the shared registry under its semaphore; a server with no metrics file keeps none. */
    private static function update(callable $change): void
    {
        $file = getenv('FORTIS_METRICS_FILE');
        if ($file === false || $file === '') {
            return;
        }
        $key = shared_key($file);
        $sem = sem_get($key, 1, 0600, false);
        $shm = shm_attach($key, SHARED_BYTES, 0600);
        sem_acquire($sem);
        try {
            shm_put_var($shm, 1, $change(shm_has_var($shm, 1) ? shm_get_var($shm, 1) : []));
        } finally {
            sem_release($sem);
            shm_detach($shm);
        }
    }

    private static function observe(?array &$h, array $bounds, int $ns): void
    {
        $h ??= ['buckets' => array_fill(0, count($bounds), 0), 'count' => 0, 'sum' => 0];
        foreach ($bounds as $i => $bound) {
            if ($ns <= $bound) {
                $h['buckets'][$i]++;
            }
        }
        $h['count']++;
        $h['sum'] += $ns;
    }

    /** A registry as the host's exposition: its families, series order, labels, buckets and exact sums. */
    public static function exposition(array $r): string
    {
        $labels = function (array $pairs): string {
            $parts = [];
            foreach ($pairs as $k => $v) {
                $parts[] = $k . '="' . str_replace(['\\', '"', "\n"], ['\\\\', '\\"', '\\n'], (string) $v) . '"';
            }
            return '{' . implode(',', $parts) . '}';
        };
        $histogram = function (string $name, array $pairs, array $bounds, array $h) use ($labels): string {
            $out = '';
            foreach ($bounds as $i => $bound) {
                $out .= $name . '_bucket' . $labels($pairs + ['le' => seconds($bound)]) . ' ' . $h['buckets'][$i] . "\n";
            }
            $out .= $name . '_bucket' . $labels($pairs + ['le' => '+Inf']) . ' ' . $h['count'] . "\n";
            $out .= $name . '_sum' . $labels($pairs) . ' ' . seconds($h['sum']) . "\n";
            return $out . $name . '_count' . $labels($pairs) . ' ' . $h['count'] . "\n";
        };
        $family = fn (string $name, string $kind, string $help): string => "# HELP $name $help\n# TYPE $name $kind\n";
        $sorted = function (string $family) use ($r): array {
            $rows = $r[$family] ?? [];
            ksort($rows, SORT_STRING);
            return $rows;
        };
        $out = $family('http_requests_total', 'counter', 'Requests answered, by method, route template and status.');
        foreach ($sorted('requests') as $k => $n) {
            [$m, $route, $s] = explode("\0", (string) $k);
            $out .= 'http_requests_total' . $labels(['method' => $m, 'route' => $route, 'status' => $s]) . " $n\n";
        }
        $name = 'http_request_duration_seconds';
        $out .= $family($name, 'histogram', 'Time to answer a request, by method and route template.');
        foreach ($sorted('durations') as $k => $h) {
            [$m, $route] = explode("\0", (string) $k);
            $out .= $histogram($name, ['method' => $m, 'route' => $route], self::BUCKETS, $h);
        }
        $out .= $family('http_requests_in_flight', 'gauge', 'Requests being answered, by route template.');
        foreach ($sorted('in_flight') as $route => $n) {
            $out .= 'http_requests_in_flight' . $labels(['route' => $route]) . " $n\n";
        }
        $out .= $family('http_request_failures_total', 'counter', 'Requests that failed, by route template and failure code.');
        foreach ($sorted('failures') as $k => $n) {
            [$route, $code] = explode("\0", (string) $k);
            $out .= 'http_request_failures_total' . $labels(['route' => $route, 'code' => $code]) . " $n\n";
        }
        if (!empty($r['database'])) {
            $name = 'db_client_operation_duration_seconds';
            $out .= $family($name, 'histogram', 'Time for a database operation, by system, operation and collection.');
            foreach ($sorted('database') as $k => $h) {
                [$o, $c] = explode("\0", (string) $k);
                $out .= $histogram($name, ['system' => 'sqlite', 'operation' => $o, 'collection' => $c], self::CLIENT_BUCKETS, $h);
            }
        }
        return $out;
    }
}

function metrics(): Metrics
{
    static $m = null;
    return $m ??= new Metrics();
}

final class Problem extends Exception
{
    public function __construct(public int $status, public string $problemCode, public ?string $parameter = null,
                                public array $headers = [])
    {
        parent::__construct($problemCode);
    }
}

/**
 * One connection with the data kit's settings: a regular file that is not a link, then the pragmas and WAL. The
 * development server has no start, so a missing file is made here, as the other services' start makes it; every
 * server the apparatus measures starts on an existing one, so a request makes one `lstat`.
 */
function connect(string $path): PDO
{
    $begun = hrtime(true);
    try {
        $st = @lstat($path);
        if ($st === false) {
            $first = new PDO('sqlite:' . $path);
            $first->exec(CREATE_TABLE);
            $first = null;
            $st = @lstat($path);
        }
        if ($st === false || ($st['mode'] & 0170000) !== 0100000) {
            throw new Problem(503, 'data.unavailable');
        }
        $db = new PDO('sqlite:' . $path, null, null, [
            PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
            PDO::ATTR_TIMEOUT => 5,
            PDO::SQLITE_ATTR_OPEN_FLAGS => PDO::SQLITE_OPEN_READWRITE,
        ]);
        $db->exec('PRAGMA trusted_schema = OFF');
        $db->exec('PRAGMA cell_size_check = ON');
        $db->exec('PRAGMA foreign_keys = ON');
        $db->exec('PRAGMA synchronous = FULL');
        if (strtolower((string) $db->query('PRAGMA journal_mode=WAL')->fetchColumn()) !== 'wal') {
            throw new Problem(503, 'data.unavailable');
        }
        return $db;
    } finally {
        metrics()->db('CONNECT', '', hrtime(true) - $begun);
    }
}

/** A stored row as the model decodes it: `name` 1 to 40 scalars, then `stock` 0 to 1,000,000 (and `id` positive). */
function checked(array $row): array
{
    $item = ['id' => (int) $row['id'], 'name' => $row['name'], 'stock' => (int) $row['stock']];
    if ($item['id'] < 1) {
        bad_row('integer outside 1..');
    }
    $scalars = is_string($item['name']) ? mb_strlen($item['name'], 'UTF-8') : -1;
    if ($scalars < 1 || $scalars > 40) {
        bad_row('string of ' . $scalars . ' scalars outside 1..40');
    }
    if ($item['stock'] < 0 || $item['stock'] > 1000000) {
        bad_row('integer outside 0..1000000');
    }
    return $item;
}

/** A row outside the model: its runtime-failure record, then the 500 problem. */
function bad_row(string $detail): never
{
    file_put_contents('php://stderr', '{"code": "refinement.out_of_range", "kind": "runtime-failure", "payload": {"detail": '
        . json_encode($detail, JSON_OUT) . '}, "rule": "LANG-10-06"}' . "\n");
    throw new Problem(500, 'data.bad_row');
}

function find(PDO $db, int $id): ?array
{
    $rows = run($db, FIND, [$id], 'SELECT', 'items');
    return $rows === [] ? null : checked($rows[0]);
}

/**
 * A statement, observed under the operation and table the data kit labels it with, as the kit observes one: from
 * its preparation until its rows have been read and it is finished. Its rows, or with `$rows` false the number of
 * rows it changed.
 */
function run(PDO $db, string $sql, array $params, string $operation, string $collection, bool $rows = true): array|int
{
    $begun = hrtime(true);
    try {
        $s = $db->prepare($sql);
        foreach ($params as $i => $value) {
            $s->bindValue($i + 1, $value, is_int($value) ? PDO::PARAM_INT : PDO::PARAM_STR);
        }
        $s->execute();
        $out = $rows ? $s->fetchAll(PDO::FETCH_ASSOC) : $s->rowCount();
        $s->closeCursor();
        $s = null;
        return $out;
    } finally {
        metrics()->db($operation, $collection, hrtime(true) - $begun);
    }
}

/** The item body: an unknown key first, then `name` and `stock` in that order, each decoded and range-checked. */
function item_body(string $text): array
{
    try {
        $data = json_decode($text, false, 512, JSON_THROW_ON_ERROR | JSON_BIGINT_AS_STRING);
    } catch (JsonException) {
        throw new Problem(422, 'codec.invalid', 'item');
    }
    if (!($data instanceof stdClass)) {
        throw new Problem(422, 'codec.invalid', 'item');
    }
    $fields = get_object_vars($data);
    foreach (array_keys($fields) as $key) {
        if ($key !== 'name' && $key !== 'stock') {
            throw new Problem(422, 'codec.unknown_field', 'item');
        }
    }
    if (!array_key_exists('name', $fields) || !is_string($fields['name'])) {
        throw new Problem(422, 'codec.invalid', 'item');
    }
    $scalars = mb_strlen($fields['name'], 'UTF-8');
    if ($scalars < 1 || $scalars > 40) {
        throw new Problem(422, 'refinement.out_of_range', 'item');
    }
    if (!array_key_exists('stock', $fields) || !is_int($fields['stock'])) {
        throw new Problem(422, 'codec.invalid', 'item');
    }
    if ($fields['stock'] < 0 || $fields['stock'] > 1000000) {
        throw new Problem(422, 'refinement.out_of_range', 'item');
    }
    return $fields;
}

/** Decimal seconds, exactly, without trailing zeros: the access record's `duration`. */
function seconds(int $ns): string
{
    $whole = intdiv($ns, 1000000000);
    $frac = $ns % 1000000000;
    return $frac === 0 ? (string) $whole : $whole . '.' . rtrim(sprintf('%09d', $frac), '0');
}

function data_failure(PDOException $e): Problem
{
    $code = (int) ($e->errorInfo[1] ?? 0);
    return match ($code) {
        5, 6 => new Problem(503, 'data.busy'),
        19 => new Problem(409, 'data.conflict'),
        default => new Problem(503, 'data.unavailable'),
    };
}

function database_file(): string
{
    $root = getenv('FORTIS_DEV_ROOT');
    return ($root === false || $root === '' ? '.' : $root) . '/' . (getenv('APP__DATABASE_PATH') ?: 'crud.db');
}

function serve(string $method, string $path, string $request): array
{
    $file = database_file();
    if ($path === '/items') {
        $route = '/items';
        $action = match ($method) { 'GET' => 'count', 'POST' => 'create', default => null };
        $allow = 'GET, POST';
    } elseif (preg_match('#^/items/([1-9][0-9]{0,18})$#D', $path, $m) && ($m[1] === (string) (int) $m[1])) {
        $route = '/items/{id}';
        $id = (int) $m[1];
        $action = match ($method) { 'GET' => 'read', 'PUT' => 'update', 'DELETE' => 'delete', default => null };
        $allow = 'DELETE, GET, PUT';
    } else {
        metrics()->started('unmatched');
        return ['unmatched', new Problem(404, 'http.not_found')];
    }
    if ($action === null) {
        metrics()->started('unmatched');
        return ['unmatched', new Problem(405, 'http.method_not_allowed', null, ['Allow: ' . $allow])];
    }
    metrics()->started($route);
    $given = $_SERVER['HTTP_X_API_KEY'] ?? null;
    $key = (string) getenv('APP__API_KEY');
    if ($given === null || $key === '' || !hash_equals($key, $given)) {
        $reason = $given === null ? 'auth.missing' : 'auth.unknown_key';
        file_put_contents('php://stderr', '{"fields": {"reason": "' . $reason . '"}, "function": "host", "kind": "log", "level": "warn", "message": "authentication refused", "request": "' . $request . '", "route": "' . $route . '", "rule": "LANG-13-04"}' . "\n");
        return [$route, new Problem(401, 'http.unauthorized', null, ['WWW-Authenticate: Bearer'])];
    }
    try {
        $body = ($action === 'create' || $action === 'update') ? item_body((string) file_get_contents('php://input')) : null;
        $db = connect($file);
        switch ($action) {
            case 'count':
                return [$route, 200, ['count' => (int) run($db, COUNT, [-1], 'SELECT', '')[0]['count']]];
            case 'read':
                $item = find($db, $id);
                return $item === null ? [$route, new Problem(404, 'crud.no_such_item')] : [$route, 200, $item];
            case 'create':
                return [$route, 201, checked(run($db, CREATE, [$body['name'], $body['stock']], 'INSERT', 'items')[0])];
            case 'update':
                if (find($db, $id) === null) {
                    return [$route, new Problem(404, 'crud.no_such_item')];
                }
                if (run($db, SAVE, [$body['name'], $body['stock'], $id], 'UPDATE', 'items', false) !== 1) {
                    return [$route, new Problem(409, 'data.conflict')];
                }
                return [$route, 200, ['id' => $id, 'name' => $body['name'], 'stock' => $body['stock']]];
            default:
                if (find($db, $id) === null) {
                    return [$route, new Problem(404, 'crud.no_such_item')];
                }
                if (run($db, DELETE, [$id], 'DELETE', 'items', false) !== 1) {
                    return [$route, new Problem(409, 'data.conflict')];
                }
                return [$route, 200, ['id' => $id]];
        }
    } catch (Problem $p) {
        return [$route, $p];
    } catch (PDOException $e) {
        return [$route, data_failure($e)];
    }
}
