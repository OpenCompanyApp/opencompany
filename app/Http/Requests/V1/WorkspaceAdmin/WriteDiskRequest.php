<?php

namespace App\Http\Requests\V1\WorkspaceAdmin;

use App\Http\Requests\V1\V1Request;

/** Disk inputs permit known adapter fields only. Credentials are write-only. */
class WriteDiskRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        $creating = $this->isMethod('POST');

        return [
            'name' => $creating ? 'required|string|max:255' : 'sometimes|required|string|max:255',
            'driver' => $creating ? 'required|in:local,s3,sftp' : 'prohibited',
            'enabled' => $creating ? 'prohibited' : 'sometimes|boolean:strict',
            'config' => 'sometimes|array:key,secret,region,bucket,endpoint,host,port,username,password,private_key,root',
            'config.key' => 'sometimes|required|string|max:4096',
            'config.secret' => 'sometimes|required|string|max:4096',
            'config.region' => 'sometimes|required|string|max:255',
            'config.bucket' => 'sometimes|required|string|max:255',
            'config.endpoint' => 'sometimes|nullable|url:http,https|max:2048',
            'config.host' => 'sometimes|required|string|max:255',
            'config.port' => 'sometimes|nullable|integer|between:1,65535',
            'config.username' => 'sometimes|required|string|max:255',
            'config.password' => 'sometimes|nullable|string|max:4096',
            'config.private_key' => 'sometimes|nullable|string|max:16384',
            'config.root' => 'sometimes|nullable|string|max:2048',
        ];
    }
}
