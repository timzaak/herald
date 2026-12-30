import { Sidebar } from '@/components/admin/sidebar'
import { Header } from '@/components/admin/header'
import { Menu, X } from 'lucide-react'
import { useState } from 'react'
import { Button } from '@/components/ui/button'
import {
  Drawer,
  DrawerClose,
  DrawerContent,
  DrawerTitle,
  DrawerTrigger,
} from '@/components/ui/drawer'
import { m } from '@/paraglide/messages'
import { Outlet } from '@tanstack/react-router'
import { OnboardingOrchestrator } from '@/components/onboarding/onboarding-orchestrator'

export function AdminDashboardLayout() {
  // Controlled so selecting the current route closes the drawer too — a
  // pathname key remount misses that.
  const [navOpen, setNavOpen] = useState(false)
  return (
    <div className="flex h-screen bg-background">
      <div className="hidden md:block">
        <Sidebar />
      </div>
      <div className="flex-1 flex flex-col overflow-hidden">
        <Header>
          <Drawer direction="left" open={navOpen} onOpenChange={setNavOpen}>
            <DrawerTrigger asChild>
              <Button
                variant="ghost"
                className="size-11 md:hidden"
                aria-label={m['nav_profile.admin_console']()}
              >
                <Menu />
              </Button>
            </DrawerTrigger>
            <DrawerContent
              aria-describedby={undefined}
              className="data-[vaul-drawer-direction=left]:w-64"
            >
              <DrawerTitle className="sr-only">{m['nav_profile.admin_console']()}</DrawerTitle>
              <DrawerClose asChild>
                <Button
                  variant="ghost"
                  className="absolute right-2 top-2 size-11 text-sidebar-foreground"
                  aria-label={m['common.close']()}
                >
                  <X />
                </Button>
              </DrawerClose>
              <Sidebar onNavigate={() => setNavOpen(false)} />
            </DrawerContent>
          </Drawer>
        </Header>
        <main className="flex-1 overflow-y-auto p-4 md:p-6">
          <Outlet />
        </main>
      </div>
      {/* First-login guidance overlay; pure presentation layer that degrades
          to nothing on any internal failure. */}
      <OnboardingOrchestrator />
    </div>
  )
}
