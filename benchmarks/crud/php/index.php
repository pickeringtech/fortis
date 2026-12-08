<?php
// The PHP development baseline's entry: PHP's development server runs it once per request (see crud.php).
declare(strict_types=1);

require __DIR__ . '/crud.php';

$started = hrtime(true);
$request = bin2hex(random_bytes(16));
$method = $_SERVER['REQUEST_METHOD'];
$path = strtok($_SERVER['REQUEST_URI'], '?');
$answer = serve($method, $path === false ? '' : $path, $request);
[$route, $outcome] = $answer;
$failure = null;
$headers = [];
if ($outcome instanceof Problem) {
    $status = $outcome->status;
    $failure = $outcome->problemCode;
    $headers = $outcome->headers;
    $problem = ['type' => 'about:blank', 'title' => TITLES[$status] ?? 'Error', 'status' => $status,
                'code' => $failure, 'requestId' => $request];
    if ($outcome->parameter !== null) {
        $problem['parameter'] = $outcome->parameter;
    }
    $body = json_encode($problem, JSON_OUT);
    $type = 'application/problem+json';
} else {
    $status = $outcome;
    $body = json_encode($answer[2], JSON_OUT);
    $type = 'application/json';
}
http_response_code($status);
header('Content-Type: ' . $type);
header('X-Request-Id: ' . $request);
foreach ($headers as $h) {
    header($h);
}
// the access record is written before the body, as the other services write theirs before they answer
$ns = hrtime(true) - $started;
metrics()->finished($method, $route, $status, $ns, $failure);
$record = '{"duration": "' . seconds($ns) . '", '
    . ($failure === null ? '' : '"failure": "' . $failure . '", ')
    . '"kind": "access", "method": ' . json_encode($method, JSON_OUT) . ', "request": "' . $request . '", "route": "'
    . $route . '", "rule": "PLAT-04-06", "status": ' . $status . ',"client":"127.0.0.1","scheme":"http" }' . "\n";
file_put_contents('php://stderr', $record);
echo $body;
