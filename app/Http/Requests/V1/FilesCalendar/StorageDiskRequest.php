<?php

namespace App\Http\Requests\V1\FilesCalendar;

use App\Http\Requests\V1\V1Request;

/** Accepts explicit driver options, never allowing a config key to override the driver. */
class StorageDiskRequest extends V1Request
{
    public function rules(): array
    {
        $option = ['sometimes', 'required', 'string', 'max:16384'];
        $clearable = ['sometimes', 'nullable', 'string', 'max:16384'];

        return [
            'name' => [$this->isMethod('POST') ? 'required' : 'sometimes', 'required', 'string', 'max:255'],
            'driver' => [$this->isMethod('POST') ? 'required' : 'prohibited', 'in:local,s3,sftp'],
            'enabled' => $this->isMethod('POST') ? ['prohibited'] : ['sometimes', 'required', 'boolean:strict'],
            'config' => ['sometimes', 'array:key,secret,region,bucket,endpoint,host,port,username,password,private_key,passphrase,root'],
            'config.key' => $option,
            'config.secret' => $option,
            'config.region' => $option,
            'config.bucket' => $option,
            'config.endpoint' => $clearable,
            'config.host' => $option,
            'config.port' => $clearable,
            'config.username' => $option,
            'config.password' => $option,
            'config.private_key' => $option,
            'config.passphrase' => $option,
            'config.root' => $clearable,
        ];
    }

    /**
     * Adapter option names are private implementation details of the storage driver.
     *
     * @return array<string, mixed>
     */
    public function fields(): array
    {
        $fields = $this->validated();
        if (isset($fields['config']['private_key'])) {
            $fields['config']['privateKey'] = $fields['config']['private_key'];
            unset($fields['config']['private_key']);
        }

        return $fields;
    }
}
