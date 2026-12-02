<?php

namespace Database\Seeders;

use Illuminate\Database\Seeder;

/**
 * Builds the backend contract fixtures in a dedicated browser test database.
 * Additional area seeders own their own data and run after the base fixture.
 */
class E2ESeeder extends Seeder
{
    public function run(): void
    {
        $this->call(E2E\BaseSeeder::class);

        foreach (glob(__DIR__.'/E2E/*Seeder.php') ?: [] as $file) {
            $name = basename($file, '.php');

            if ($name !== 'BaseSeeder') {
                $this->call(__NAMESPACE__.'\\E2E\\'.$name);
            }
        }
    }
}
