<?php
declare(strict_types=1);

namespace App\Queue;

use App\Worker\Pool;
use function App\helper;

const LIMIT = 10, OTHER = 20;

interface Runner
{
    const RETRIES = 3;
    public function run(Job $job): void;
}

trait Logs
{
    protected function log(string $message): void {}
    abstract public function name(): string;
    public static function make(): static { return new static(); }
}

abstract class Queue implements Runner
{
    use Logs;

    public const DEFAULT = 5;
    private const A = 1, B = 2;
    protected array $jobs = [];

    public function __construct(private Pool $pool) {}

    public function run(Job $job): void
    {
        $fn = function () { return 1; };
        $arrow = fn($x) => $x + 1;
        $anon = new class {
            const INNER = 1;
            public function inner() {}
        };
        function declared_inside() {}
    }

    abstract protected function next(): ?Job;
    final public static function build(): static {}
}

final class Job {}

enum Status: string
{
    case Active = 'active';
    const DEFAULT = self::Active;
    public function label(): string { return ''; }
}

function helper(int ...$values): int { return 0; }

namespace App\Worker;

class Pool
{
    public function size(): int { return 0; }
}

function spawn() {}

namespace Third;

const X = 1;
