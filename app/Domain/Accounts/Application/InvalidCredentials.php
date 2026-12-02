<?php

namespace App\Domain\Accounts\Application;

use Illuminate\Validation\ValidationException;

/** Credential failure shares the Breeze field error and gives v1 a stable discriminator. */
class InvalidCredentials extends ValidationException {}
