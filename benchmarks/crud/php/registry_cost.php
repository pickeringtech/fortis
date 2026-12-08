<?php
// What the PHP baseline's shared registry costs a request (benchmarks/PREREGISTRATION-v1.0.md, X-1268), measured on
// the PHP and the flags the baseline is measured with, outside any timed phase:
//
//   php PHP_FLAGS registry_cost.php ITERATIONS SPEC
//
// crud_bench.py's `registry_cost` runs it on the server's CPUs, with FORTIS_METRICS_FILE naming a file of the run's
// own, so that the registry it fills is a System V segment of its own, never a server's. SPEC is `registry_spec()`:
// each kind of request's method, route, status, database operations and share of a cycle of twenty. It first fills
// the registry with every series a finished unit has (each kind's request count, duration histogram and database
// histograms, and the in-flight gauges), then times ITERATIONS requests in the mix's proportions: for each, the two
// calls that update the shared registry, `Metrics::started` and `Metrics::finished` (each one locked read and write
// of the whole registry), with the request's database observations made between them, untimed, as a request makes
// them. It prints one JSON object: the median, minimum and maximum of a request's two updates together (`pair_ns`),
// each call's median, and the registry's serialized size. Then it removes its segment and semaphore.
declare(strict_types=1);

require __DIR__ . '/crud.php';

$iterations = (int) ($argv[1] ?? 0);
$spec = json_decode($argv[2] ?? '', true);
$file = getenv('FORTIS_METRICS_FILE');
if ($iterations < 1 || !is_array($spec) || $spec === [] || $file === false || $file === '') {
    fwrite(STDERR, "registry_cost.php: ITERATIONS, SPEC and FORTIS_METRICS_FILE are required\n");
    exit(2);
}

/** A request's metric calls, as index.php and serve() make them; the times of its two registry updates. */
function request(Metrics $m, array $kind): array
{
    $t0 = hrtime(true);
    $m->started($kind['route']);
    $t1 = hrtime(true);
    foreach ($kind['operations'] as [$operation, $collection]) {
        $m->db($operation, $collection, 150000);
    }
    $t2 = hrtime(true);
    $m->finished($kind['method'], $kind['route'], $kind['status'], 400000, null);
    $t3 = hrtime(true);
    return [$t1 - $t0, $t3 - $t2];
}

function nearest(array $sorted, float $q): int
{
    return $sorted[max(1, (int) ceil($q * count($sorted))) - 1];
}

$key = shared_key($file);
$sem = sem_get($key, 1, 0600, false);
$shm = shm_attach($key, SHARED_BYTES, 0600);
if (shm_has_var($shm, 1)) {
    shm_remove_var($shm, 1);
}
$m = new Metrics();
$cycle = [];
foreach ($spec as $kind) {
    request($m, $kind);
    $cycle = array_merge($cycle, array_fill(0, (int) $kind['share'], $kind));
}
$pairs = $starts = $finishes = [];
for ($i = 0; $i < $iterations; $i++) {
    [$start, $finish] = request($m, $cycle[$i % count($cycle)]);
    $pairs[] = $start + $finish;
    $starts[] = $start;
    $finishes[] = $finish;
}
$registry = shm_get_var($shm, 1);
shm_remove($shm);
sem_remove($sem);
sort($pairs);
sort($starts);
sort($finishes);
echo json_encode([
    'schema' => 'crud-php-registry/v1', 'php' => PHP_VERSION, 'iterations' => $iterations,
    'pair_ns' => ['p50' => nearest($pairs, 0.5), 'min' => $pairs[0], 'max' => $pairs[count($pairs) - 1],
                  'p90' => nearest($pairs, 0.9)],
    'started_p50_ns' => nearest($starts, 0.5), 'finished_p50_ns' => nearest($finishes, 0.5),
    'registry_bytes' => strlen(serialize($registry)), 'requests' => array_sum($registry['requests'] ?? []),
], JSON_UNESCAPED_SLASHES), "\n";
