<?php

namespace Edge\Shapes;

interface Shape
{
    public function area(): float;
}

trait Describes
{
    public function describe(): string { $s = "日本語😀"; return $s . static::class; }
}

final class Circle implements Shape
{
    use Describes;

    public const PI = 3.14159;

    public function __construct(private float $radius) {}

    public function area(): float
    {
        return self::PI * $this->radius ** 2;
    }
}

function total(Shape ...$shapes): float
{
    return array_sum(array_map(fn (Shape $s) => $s->area(), $shapes));
}

namespace Edge\Other;

function größe(): int
{
    return 1;
}
