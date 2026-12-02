<?php

namespace App\Http\Requests\V1\Work;

use App\Http\Requests\V1\V1Request;
use App\Models\PolicyGrant;
use DateTimeImmutable;
use Illuminate\Validation\ValidationException;
use Illuminate\Validation\Validator;

/** Validate only the human's choice. Eligibility and clock checks belong to the locked decision. */
class ApprovalDecisionRequest extends V1Request
{
    private ?DateTimeImmutable $expiry = null;

    public function validationData(): array
    {
        // Use the JSON object as sent. Normalization must not make a padded
        // timestamp or scope valid, or turn explicit null into an omission.
        $object = $this->isJson() ? json_decode($this->getContent()) : null;
        if (! $object instanceof \stdClass) {
            throw ValidationException::withMessages(['body' => 'A JSON object is required.']);
        }

        $fields = get_object_vars($object);
        $unknown = array_diff_key($fields, $this->rules());
        if ($unknown !== []) {
            throw ValidationException::withMessages(array_fill_keys(array_keys($unknown), 'This field is not allowed.'));
        }

        return $fields;
    }

    public function rules(): array
    {
        return [
            'decision' => ['required', 'string', 'in:approved,rejected'],
            'scope' => ['sometimes'],
            'expires_at' => ['sometimes'],
        ];
    }

    /**
     * Report a single field error in contract order where the choice and
     * expiry depend on each other. Future eligibility requires a locked row.
     *
     * @return list<callable(Validator): void>
     */
    public function after(): array
    {
        return [function (Validator $validator): void {
            if ($validator->errors()->isNotEmpty()) {
                return;
            }

            $fields = $validator->getData();
            $scope = $fields['scope'] ?? null;
            $hasScope = array_key_exists('scope', $fields);
            $field = 'scope';
            $message = match (true) {
                $hasScope && ! is_string($scope) => 'Choose a scope.',
                $hasScope && $fields['decision'] === 'rejected' => 'Only an approval can create an exception.',
                default => null,
            };
            if ($message === null && $scope !== 'until' && array_key_exists('expires_at', $fields)) {
                $field = 'expires_at';
                $message = 'Only a time-limited exception has an expiry.';
            }
            if ($message === null && $hasScope && ! in_array($scope, PolicyGrant::SCOPES, true)) {
                $message = 'Choose a scope.';
            }
            if ($message === null && $scope === 'until') {
                $this->expiry = $this->parseExpiry($fields['expires_at'] ?? null);
                if ($this->expiry === null) {
                    $field = 'expires_at';
                    $message = 'Enter an RFC 3339 expiry.';
                }
            }

            if ($message !== null) {
                $validator->errors()->add($field, $message);
            }
        }];
    }

    /** Return the parsed UTC instant, available only for a valid until choice. */
    public function expiry(): ?DateTimeImmutable
    {
        return $this->expiry;
    }

    /** Match the shared Timestamp format and reject dates PHP would silently normalize. */
    private function parseExpiry(mixed $value): ?DateTimeImmutable
    {
        if (! is_string($value)
            || preg_match('/\A(\d{4})-(\d{2})-(\d{2})[Tt](?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d+)?Z\z/', $value, $date) !== 1
            || ! checkdate((int) $date[2], (int) $date[3], (int) $date[1])) {
            return null;
        }

        return new DateTimeImmutable($value);
    }
}
