<?php

namespace Tests\Browser;

use App\Models\User;
use Laravel\Dusk\Browser;
use Tests\DuskTestCase;

class ChatTest extends DuskTestCase
{

    /**
     * Test navigation to chat from sidebar.
     */
    public function test_navigate_to_chat_from_sidebar(): void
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
}
