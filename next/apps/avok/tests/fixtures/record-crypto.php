<?php

// Public fixture material only. Run from the repository root with Composer dependencies installed.
require 'vendor/autoload.php';

use Illuminate\Encryption\Encrypter;

$app = str_repeat('a', 32);
$vault = str_repeat('v', 32);
$plaintext = 'A Laravel ciphertext fixture — café.';
$password = 'fixture-password';

echo json_encode([
    'app_key' => 'base64:'.base64_encode($app),
    'vault_key' => 'base64:'.base64_encode($vault),
    'plaintext' => $plaintext,
    'app_ciphertext' => (new Encrypter($app, 'AES-256-CBC'))->encryptString($plaintext),
    'vault_ciphertext' => (new Encrypter($vault, 'AES-256-CBC'))->encryptString($plaintext),
    'password' => $password,
    'bcrypt_hash' => password_hash($password, PASSWORD_BCRYPT, ['cost' => 4]),
], JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR).PHP_EOL;
