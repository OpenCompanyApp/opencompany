<?php

namespace Tests\Browser;

use App\Models\User;
use Laravel\Dusk\Browser;
use Tests\DuskTestCase;

class NavigationTest extends DuskTestCase
{
    /**
     * Test that sidebar navigation links are visible.
     */
    public function test_sidebar_navigation_links(): void
    {
        $user = User::factory()->create();

        $this->browse(function (Browser $browser) use ($user) {
            $browser->loginAs($user)
                ->visit('/')
                ->pause(2000)
                ->assertSee('Chat')
                ->assertSee('Tasks')
                ->assertSee('Activity')
                ->assertSee('Approvals')
                ->assertSee('Docs');
        });
    }

    /**
     * Test navigate to chat.
     */
    public function test_navigate_to_chat(): void
    {
        $user = User::factory()->create();

        $this->browse(function (Browser $browser) use ($user) {
            $browser->loginAs($user)
                ->visit('/')
                ->pause(2000)
                ->clickLink('Chat')
                ->pause(1000)
                ->assertPathIs('/chat');
        });
    }

    /**
     * Test navigate to docs.
     */
    public function test_navigate_to_docs(): void
    {
        $user = User::factory()->create();

        $this->browse(function (Browser $browser) use ($user) {
            $browser->loginAs($user)
                ->visit('/')
                ->pause(2000)
                ->clickLink('Docs')
                ->pause(1000)
                ->assertPathIs('/docs');
        });
    }
}
