<?php

namespace App\Http\Requests\V1\Integrations;

use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\Integrations\Application\ManageProviderSettings;

/** Validates only fields in the matched provider definition. */
class ProviderSettingsRequest extends ProviderAccountRequest
{
    public function authorize(AuthorizationService $authorization): bool
    {
        $authorization->authorize($this->actor(), 'settings.update', workspace());

        return true;
    }

    public function validationData(): array
    {
        // Only the alias comes from the query string. Credentials must remain
        // in the body and must never be accepted from URL parameters.
        return $this->onlyBody() + array_intersect_key($this->query(), ['account' => true]);
    }

    /** @return array<string, mixed> */
    private function onlyBody(): array
    {
        $body = $this->isJson() ? $this->json()->all() : $this->request->all();

        return array_intersect_key($body, ['enabled' => true, 'config' => true]);
    }

    public function rules(): array
    {
        $providers = app(ManageProviderSettings::class);
        $definition = $providers->definition($this->route('provider_category'), $this->route('provider'));
        $fields = array_filter($providers->fields($definition), fn (array $field): bool => $field['type'] !== 'oauth_connect');

        $rules = [
            ...parent::rules(),
            'enabled' => ['sometimes', 'required', 'boolean'],
            'config' => ['sometimes', 'array:'.implode(',', array_keys($fields))],
        ];

        foreach ($fields as $key => $field) {
            $rules["config.{$key}"] = match ($field['type']) {
                'url' => ['nullable', 'string', 'max:2048', 'url:http,https'],
                'bool', 'boolean' => ['nullable', 'boolean'],
                'array' => ['nullable', 'array', 'list', 'max:100'],
                'number' => ['nullable', 'numeric'],
                'agent_select' => ['nullable', 'uuid'],
                default => ['nullable', 'string', 'max:8192'],
            };

            if ($field['type'] === 'array') {
                $rules["config.{$key}.*"] = ['required', 'string', 'max:2048'];
            }
        }

        return $rules;
    }
}
