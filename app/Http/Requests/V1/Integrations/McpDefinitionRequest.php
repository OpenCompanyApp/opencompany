<?php

namespace App\Http\Requests\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Http\Requests\V1\V1Request;
use App\Services\Mcp\McpUrlPolicy;
use Closure;
use Illuminate\Support\Str;

/**
 * Validates definitions consistently for persistence and connection checks.
 * The MCP transport separately rechecks policy on every outgoing request.
 */
class McpDefinitionRequest extends V1Request
{
    public function authorize(AuthorizationService $authorization): bool
    {
        // URL validation may resolve DNS. Only authorized administrators can
        // trigger validation, and an unknown server cannot reach that path.
        $authorization->authorize($this->actor(), 'settings.update', workspace());
        if (($id = $this->route('server')) !== null) {
            abort_unless(is_string($id) && Str::isUuid($id), 404);
            app(\App\Domain\Integrations\Application\ManageMcpServers::class)->find($id);
        }

        return true;
    }

    public function rules(): array
    {
        $operation = $this->route()?->getActionMethod();
        $check = $operation === 'check' || $operation === 'checkDraft';

        $rules = [
            'url' => [
                'bail',
                in_array($operation, ['store', 'checkDraft'], true) ? 'required' : 'sometimes',
                'required', 'string', 'max:2048', 'url:http,https',
                function (string $attribute, mixed $value, Closure $fail): void {
                    if (is_string($value) && ($violation = app(McpUrlPolicy::class)->violation($value)) !== null) {
                        $fail($violation);
                    }
                },
            ],
            'auth_type' => ['sometimes', 'required', 'in:none,bearer,header'],
            'auth_config' => ['sometimes', 'array:token,header_name,header_value'],
            'auth_config.token' => ['sometimes', 'required', 'string', 'max:4096'],
            'auth_config.header_name' => ['sometimes', 'required', 'string', 'max:128', 'regex:/^[A-Za-z0-9!#$%&\x27*+.^_`|~-]+$/D'],
            'auth_config.header_value' => ['sometimes', 'required', 'string', 'max:4096'],
            'timeout' => ['sometimes', 'required', 'integer', 'min:5', 'max:300'],
        ];

        if (! $check) {
            $rules += [
                'name' => [$operation === 'store' ? 'required' : 'sometimes', 'required', 'string', 'max:255'],
                'icon' => ['sometimes', 'required', 'string', 'max:100'],
                'description' => ['sometimes', 'nullable', 'string', 'max:500'],
            ];
        }

        if ($operation === 'update') {
            $rules['enabled'] = ['sometimes', 'required', 'boolean'];
        }

        return $rules;
    }
}
