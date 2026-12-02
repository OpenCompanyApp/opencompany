<?php

namespace Tests\Feature\Api\V1;

use Illuminate\Support\Facades\Route;
use Tests\Support\AssertsOpenApi;
use Tests\TestCase;

/** Prevents either implementation or spec from adding an operation by itself. */
class RouteContractTest extends TestCase
{
    use AssertsOpenApi;

    public function test_router_and_bundle_have_the_same_operations(): void
    {
        $expected = [];
        foreach ($this->openApi()->paths as $path => $operations) {
            foreach (get_object_vars($operations) as $method => $operation) {
                if (in_array($method, ['get', 'post', 'put', 'patch', 'delete', 'head', 'options', 'trace'], true)) {
                    $expected[] = strtoupper($method).' '.$path;
                }
            }
        }

        $actual = [];
        foreach (Route::getRoutes() as $route) {
            if (! str_starts_with($route->uri(), 'api/v1/')) {
                continue;
            }

            foreach ($route->methods() as $method) {
                // Laravel provides HEAD implicitly for every GET.
                if ($method !== 'HEAD' || ! in_array('GET', $route->methods(), true)) {
                    $actual[] = $method.' '.substr($route->uri(), strlen('api/v1'));
                }
            }
        }

        $this->assertNotEmpty($expected);
        $this->assertEqualsCanonicalizing($expected, $actual);
    }
}
