<?php

/**
 * Router for `php artisan serve`. PHP's CLI server discovers public/next/index.html
 * for nested SPA requests and treats the remaining URL as PATH_INFO. Restore the
 * Laravel front controller metadata so Symfony matches the whole request path.
 * Laravel's normal development router still serves existing assets directly.
 */
if (($_SERVER['SCRIPT_NAME'] ?? null) === '/next/index.html' && ! empty($_SERVER['PATH_INFO'])) {
    $_SERVER['SCRIPT_NAME'] = '/index.php';
    $_SERVER['SCRIPT_FILENAME'] = __DIR__.'/public/index.php';
    $_SERVER['PHP_SELF'] = '/index.php';
    unset($_SERVER['PATH_INFO']);
}

return require __DIR__.'/vendor/laravel/framework/src/Illuminate/Foundation/resources/server.php';
