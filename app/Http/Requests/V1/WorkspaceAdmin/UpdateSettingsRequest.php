<?php

namespace App\Http\Requests\V1\WorkspaceAdmin;

use App\Http\Requests\V1\V1Request;

/** Validates only the workspace-admin fields. Integration settings have their own contract. */
class UpdateSettingsRequest extends V1Request
{
    /** @return array<string, mixed> */
    public function rules(): array
    {
        return [
            'organization' => 'sometimes|array:org_name,org_email,org_timezone',
            'organization.org_name' => 'sometimes|nullable|string|max:255',
            'organization.org_email' => 'sometimes|nullable|email|max:255',
            'organization.org_timezone' => 'sometimes|required|timezone',
            'agents' => 'sometimes|array:auto_spawn,budget_approval_threshold',
            'agents.auto_spawn' => 'sometimes|boolean:strict',
            'agents.budget_approval_threshold' => 'sometimes|numeric|min:0',
            'notifications' => 'sometimes|array:email_notifications,slack_notifications,daily_summary',
            'notifications.email_notifications' => 'sometimes|boolean:strict',
            'notifications.slack_notifications' => 'sometimes|boolean:strict',
            'notifications.daily_summary' => 'sometimes|boolean:strict',
            'policies' => 'sometimes|array:action_policies',
            'policies.action_policies' => 'sometimes|array|list',
            'policies.action_policies.*' => 'required|array:id,name,pattern,level,cost_threshold',
            'policies.action_policies.*.id' => 'required|string|max:128|distinct',
            'policies.action_policies.*.name' => 'required|string|max:255',
            'policies.action_policies.*.pattern' => 'required|string|max:255',
            'policies.action_policies.*.level' => 'required|in:allow,require_approval,block',
            'policies.action_policies.*.cost_threshold' => 'sometimes|nullable|numeric|min:0',
            'web' => 'sometimes|array:web_search_default_provider,web_search_fallback_providers,web_fetch_default_provider,web_fetch_fallback_providers,web_fetch_allow_external,web_cache_ttl_seconds,web_search_max_results,web_fetch_max_chars,web_fetch_max_bytes,web_allowed_domains,web_blocked_domains,web_language,web_country,web_recency',
            'web.web_search_default_provider' => 'sometimes|required|string|max:100',
            'web.web_fetch_default_provider' => 'sometimes|required|string|max:100',
            'web.web_search_fallback_providers' => 'sometimes|array|list',
            'web.web_fetch_fallback_providers' => 'sometimes|array|list',
            'web.web_search_fallback_providers.*' => 'required|string|max:100',
            'web.web_fetch_fallback_providers.*' => 'required|string|max:100',
            'web.web_fetch_allow_external' => 'sometimes|boolean:strict',
            'web.web_cache_ttl_seconds' => 'sometimes|integer|min:0',
            'web.web_search_max_results' => 'sometimes|integer|between:1,20',
            'web.web_fetch_max_chars' => 'sometimes|integer|between:50,50000',
            'web.web_fetch_max_bytes' => 'sometimes|integer|min:1000',
            'web.web_allowed_domains' => 'sometimes|array|list',
            'web.web_blocked_domains' => 'sometimes|array|list',
            'web.web_allowed_domains.*' => 'required|string|max:255',
            'web.web_blocked_domains.*' => 'required|string|max:255',
            'web.web_language' => 'sometimes|nullable|string|max:35',
            'web.web_country' => 'sometimes|nullable|string|max:35',
            'web.web_recency' => 'sometimes|nullable|string|max:35',
        ];
    }
}
