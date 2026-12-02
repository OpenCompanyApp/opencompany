<?php

namespace App\Domain\Developer\Application;

use App\Services\CodeExecutionResult;
use App\Services\MrubySandboxService;

/**
 * Developer console use case. Syntax checks and snippets use an isolated
 * mruby invocation with an empty capability set and no workspace data.
 */
final class RunCodeConsole
{
    public function __construct(private MrubySandboxService $sandbox) {}

    /** Compile or execute the submitted source and return sandbox diagnostics. */
    public function run(string $source, bool $validateOnly): CodeExecutionResult
    {
        // Only agent and routine execution may supply a bridge and permission owner.
        return $this->sandbox->execute(
            code: $source,
            profile: 'console',
            validateOnly: $validateOnly,
            sourceName: 'console-code.rb',
        );
    }
}
