import { Link } from "@tanstack/react-router";
import { HomeLayout } from "fumadocs-ui/layouts/home";
import {
  ArrowDown,
  ArrowRight,
  ArrowUpRight,
  Bot,
  Check,
  ChevronDown,
  Coins,
  Copy,
  CreditCard,
  FileCheck,
  Fingerprint,
  KeyRound,
  Pause,
  Play,
  Shield,
  User,
  Users,
} from "lucide-react";
import "./home.css";
import { useState } from "react";
import type { HomeTexts } from "@/lib/home-texts";
import { baseOptions, SiteFooter } from "@/lib/layout.shared";
import { contactEmail, gitConfig } from "@/lib/shared";

const GITHUB_URL = `https://github.com/${gitConfig.user}/${gitConfig.repo}`;
const DEMO_URL = "https://auth.fornetcode.com";

// Order must match the features array in home-texts.ts
const PREVIEWS = [
  TenantPreview,
  RolePreview,
  PaymentPreview,
  CreditPreview,
  ConsentPreview,
  AgentPreview,
];

function GitHubIcon({ className }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      className={className}
      fill="currentColor"
      aria-label="GitHub"
    >
      <path d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.531 1.032 1.531 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0112 6.844c.85.004 1.705.115 2.504.337 1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.019 10.019 0 0022 12.017C22 6.484 17.522 2 12 2z" />
    </svg>
  );
}

const FAQ_PREVIEW_COUNT = 4;

export function HomePage({
  texts,
  docsLink,
}: {
  texts: HomeTexts;
  docsLink: { to: string; params: Record<string, string> };
}) {
  const [showAll, setShowAll] = useState(false);
  const [paused, setPaused] = useState(false);
  const zh = docsLink.params.lang === "zh";
  const layout = baseOptions(docsLink.params.lang);
  const docsLabel = zh ? "文档" : "Docs";
  return (
    <HomeLayout
      {...layout}
      links={[
        {
          text: docsLabel,
          url: `/${docsLink.params.lang}/docs/${docsLink.params._splat}`,
        },
        ...(layout.links ?? []),
      ]}
    >
      <div data-paused={paused} className="herald-home">
        <section className="herald-sky relative overflow-hidden text-(--panel-text)">
          <div className="relative mx-auto max-w-6xl px-6 grid items-center md:grid-cols-[1.1fr_1fr] pt-12 pb-16 md:py-20 md:pb-32">
            <div className="herald-intro relative z-10">
              <div className="flex items-center gap-3 font-mono text-sm text-(--panel-text)">
                <span aria-hidden="true" className="w-8 h-px bg-(--gold)" />
                {texts.badge}
              </div>
              <h1 className="mt-7 text-[clamp(2.25rem,5.3vw,4.5rem)] leading-[1.12] font-bold tracking-tight">
                {texts.heroTitle}{" "}
                <span className="block text-(--gold)">{texts.accent}</span>
              </h1>
              <p className="mt-6 max-w-lg text-lg leading-relaxed text-(--panel-text)">
                {texts.heroDesc}
              </p>
              <div className="mt-8 flex gap-3 flex-wrap font-semibold text-sm lg:text-base">
                <a
                  href={DEMO_URL}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1.5 rounded-[3px] px-3 lg:px-5 py-3 herald-primary"
                >
                  {texts.liveDemo}
                  <ArrowRight size={18} />
                </a>
                <a
                  href="#quick-start"
                  className="inline-flex items-center gap-1.5 rounded-[3px] px-3 lg:px-5 py-3 border border-(--edge) hover:bg-(--panel-raised)"
                >
                  {texts.local}
                  <ArrowDown size={16} />
                </a>
                <Link
                  {...docsLink}
                  className="inline-flex items-center gap-1 py-3 lg:ml-2 hover:text-(--gold)"
                >
                  {docsLabel}
                  <ArrowUpRight size={16} />
                </Link>
              </div>
              <SkillPrompt text={texts.skillPrompt} zh={zh} />
            </div>
            <AccountFlow zh={zh} />
            <button
              className="motion-reduce:hidden absolute right-5 bottom-20 z-10 rounded-[3px] border border-(--edge) p-2 hover:bg-(--panel-raised) cursor-pointer"
              type="button"
              aria-label={
                paused
                  ? zh
                    ? "继续动画"
                    : "Play animation"
                  : zh
                    ? "暂停动画"
                    : "Pause animation"
              }
              onClick={() => setPaused(!paused)}
            >
              {paused ? <Play size={15} /> : <Pause size={15} />}
            </button>
          </div>
        </section>
        <section
          id="quick-start"
          className="relative mx-auto max-w-6xl px-5 -mt-14 scroll-mt-24"
        >
          <div className="bg-(--inset) dark:bg-(--surface) border border-(--rule) p-5 md:p-8 grid lg:grid-cols-[5fr_6fr] gap-6 items-center">
            <div>
              <h2 className="text-2xl font-bold">{texts.local}</h2>
              <p className="mt-3 whitespace-pre-line text-(--muted) dark:text-(--panel-text) leading-relaxed">
                {texts.requirements}
              </p>
              <Link
                {...docsLink}
                className="inline-flex items-center gap-2 mt-4 font-semibold text-(--heading) hover:underline"
              >
                {texts.getStarted}
                <ArrowRight size={16} />
              </Link>
            </div>
            <QuickStart texts={texts} />
          </div>
        </section>
        {/* Features Section */}
        <section
          id="features"
          className="relative mt-20 scroll-mt-14 bg-(--ink) text-(--panel-text) py-20 px-5"
        >
          <div className="relative mx-auto max-w-6xl">
            <h2 className="text-center text-3xl md:text-4xl font-bold tracking-tight mb-12">
              {texts.featureSectionTitle}
            </h2>
            <div className="capabilities grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
              {texts.features.map((feature, i) => {
                const Preview = PREVIEWS[i];
                return (
                  <FeatureModule
                    key={feature.title}
                    {...feature}
                    preview={<Preview zh={zh} />}
                  />
                );
              })}
            </div>
          </div>
        </section>

        {/* Comparison */}
        <section className="relative z-10 py-20 px-4">
          <div className="max-w-4xl mx-auto">
            <div className="text-center mb-14">
              <h2 className="text-3xl md:text-4xl font-bold text-(--heading) tracking-tight">
                {texts.compareSectionTitle}
              </h2>
            </div>

            <div className="bg-(--surface) border border-(--rule) overflow-hidden">
              <div className="overflow-x-auto">
                <table className="w-full text-left border-collapse min-w-[600px]">
                  <thead>
                    <tr className="border-b border-(--rule)">
                      <th className="px-6 py-5 font-medium text-(--muted) w-1/4" />
                      <th className="px-6 py-5 w-1/4">
                        <span className="text-lg font-bold text-(--heading)">
                          {texts.compareHeaders.herald}
                        </span>
                      </th>
                      <th className="px-6 py-5 font-bold text-(--muted) w-1/4 text-lg">
                        {texts.compareHeaders.auth0}
                      </th>
                      <th className="px-6 py-5 font-bold text-(--muted) w-1/4 text-lg">
                        {texts.compareHeaders.supabase}
                      </th>
                      <th className="px-6 py-5 font-bold text-(--muted) w-1/4 text-lg">
                        {texts.compareHeaders.keycloak}
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-(--rule) text-(--muted)">
                    {texts.compareRows.map((row) => (
                      <CompareRow key={row.label} {...row} />
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        </section>

        <Divider />

        {/* FAQ */}
        <section className="relative z-10 py-20 px-4">
          <div className="max-w-3xl mx-auto">
            <div className="text-center mb-14">
              <h2 className="text-3xl md:text-4xl font-bold text-(--heading) tracking-tight">
                {texts.faqSectionTitle}
              </h2>
            </div>

            <div id="home-faq" className="border-t border-(--rule)">
              {texts.faq
                .slice(0, showAll ? undefined : FAQ_PREVIEW_COUNT)
                .map((item) => (
                  <FAQItem
                    key={item.question}
                    question={item.question}
                    answer={item.answer}
                  />
                ))}
            </div>
            {texts.faq.length > FAQ_PREVIEW_COUNT && (
              <button
                type="button"
                aria-controls="home-faq"
                aria-expanded={showAll}
                onClick={() => setShowAll(!showAll)}
                className="mt-3 mx-auto flex items-center gap-1 px-2 py-3 text-sm text-(--muted) cursor-pointer hover:text-(--heading) hover:underline underline-offset-4"
              >
                {showAll
                  ? zh
                    ? "收起"
                    : "Show less"
                  : zh
                    ? "显示更多"
                    : "Show more"}
                <ChevronDown
                  size={14}
                  className={showAll ? "rotate-180" : undefined}
                />
              </button>
            )}
          </div>
        </section>

        <Divider />

        {/* Bottom CTA */}
        <section className="relative z-10 py-20 px-4 text-center">
          <h2 className="text-3xl md:text-4xl font-bold text-(--heading) mb-8 tracking-tight max-w-3xl mx-auto">
            {texts.ctaTitle}
          </h2>

          <div className="flex flex-col sm:flex-row items-center justify-center gap-4 flex-wrap">
            <Link
              {...docsLink}
              className="flex items-center gap-2 herald-primary px-8 py-3.5 rounded-[3px] font-medium transition-all duration-200 justify-center"
            >
              {texts.getStarted}
            </Link>
            <a
              href={GITHUB_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="flex items-center gap-2 hover:bg-(--inset) text-(--heading) px-8 py-3.5 rounded-[3px] border border-(--rule) font-medium transition-all duration-200 justify-center"
            >
              <GitHubIcon className="w-5 h-5" />
              {texts.starGithub}
            </a>
          </div>

          <p className="mt-8 text-sm text-(--muted)">
            {texts.ctaContactHint}{" "}
            <a
              href={`mailto:${contactEmail}`}
              className="font-medium text-(--heading) hover:underline"
            >
              {contactEmail}
            </a>
          </p>
        </section>

        <SiteFooter lang={docsLink.params.lang} labels={texts.footer} />
      </div>
    </HomeLayout>
  );
}

const commands = `git clone ${GITHUB_URL}.git
cd herald
npm ci --prefix frontend
uv run scripts/demo-start.py`;

function QuickStart({ texts }: { texts: HomeTexts }) {
  const [status, setStatus] = useState<"copy" | "copied" | "failed">("copy");
  async function copy() {
    try {
      await navigator.clipboard.writeText(commands);
      setStatus("copied");
    } catch {
      setStatus("failed");
    }
  }
  return (
    <div className="min-w-0 rounded-[3px] bg-(--panel) text-(--panel-text)">
      <div className="flex items-center justify-between border-b border-(--edge) px-4 py-2 text-sm">
        <span className="font-mono text-(--panel-muted)">Terminal</span>
        <button
          type="button"
          onClick={copy}
          aria-live="polite"
          className="inline-flex items-center gap-2 text-(--gold) cursor-pointer hover:text-(--panel-text) py-1"
        >
          {status === "copied" ? <Check size={15} /> : <Copy size={15} />}
          {texts[status]}
        </button>
      </div>
      <pre className="p-4 text-sm leading-6 whitespace-pre-wrap break-all">
        <code>{commands}</code>
      </pre>
    </div>
  );
}

function SkillPrompt({ text, zh }: { text: string; zh: boolean }) {
  const [copied, setCopied] = useState(false);

  async function handleCopy() {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      setCopied(false);
    }
  }

  return (
    <div className="mt-6 inline-flex max-w-full items-center gap-2 rounded-[3px] border border-(--edge) bg-(--ink)/65 px-3 py-2 font-mono text-xs text-(--panel-text)">
      <span className="text-(--gold)" aria-hidden="true">
        $
      </span>
      <a
        href="/SKILL.md"
        target="_blank"
        rel="noopener noreferrer"
        className="truncate hover:text-(--gold) hover:underline underline-offset-4"
        title={zh ? "查看 SKILL.md" : "Open SKILL.md"}
      >
        {text}
      </a>
      <button
        type="button"
        onClick={handleCopy}
        aria-live="polite"
        aria-label={
          copied
            ? zh
              ? "已复制"
              : "Copied"
            : zh
              ? "复制提示词"
              : "Copy prompt"
        }
        className="ml-1 inline-flex shrink-0 cursor-pointer items-center gap-1 border-l border-(--edge) pl-2 text-(--panel-muted) hover:text-(--gold)"
      >
        {copied ? (
          <Check size={14} className="text-(--gold)" />
        ) : (
          <Copy size={14} />
        )}
        <span className="hidden sm:inline">
          {copied ? (zh ? "已复制" : "Copied") : zh ? "复制" : "Copy prompt"}
        </span>
      </button>
    </div>
  );
}

function AccountFlow({ zh }: { zh: boolean }) {
  const hubRim = 62;
  const nodePad = 36;
  const rawNodes = zh
    ? [
        {
          id: "auth",
          Icon: Fingerprint,
          label: "认证登录",
          x: -190,
          y: -76,
          left: true,
        },
        {
          id: "roles",
          Icon: Users,
          label: "角色组织",
          x: -116,
          y: 120,
          left: true,
        },
        {
          id: "billing",
          Icon: CreditCard,
          label: "订阅计费",
          x: 126,
          y: -112,
          left: false,
        },
        {
          id: "credits",
          Icon: Coins,
          label: "用量积分",
          x: 196,
          y: 66,
          left: false,
        },
      ]
    : [
        {
          id: "auth",
          Icon: Fingerprint,
          label: "Auth",
          x: -190,
          y: -76,
          left: true,
        },
        {
          id: "roles",
          Icon: Users,
          label: "Roles",
          x: -116,
          y: 120,
          left: true,
        },
        {
          id: "billing",
          Icon: CreditCard,
          label: "Billing",
          x: 126,
          y: -112,
          left: false,
        },
        {
          id: "credits",
          Icon: Coins,
          label: "Credits",
          x: 196,
          y: 66,
          left: false,
        },
      ];

  const nodes = rawNodes.map((n) => {
    const dist = Math.hypot(n.x, n.y);
    const ux = n.x / dist;
    const uy = n.y / dist;
    const x1 = ux * hubRim;
    const y1 = uy * hubRim;
    const x2 = n.x - ux * nodePad;
    const y2 = n.y - uy * nodePad;
    const path = n.left
      ? `M${x2.toFixed(1)} ${y2.toFixed(1)} L${x1.toFixed(1)} ${y1.toFixed(1)}`
      : `M${x1.toFixed(1)} ${y1.toFixed(1)} L${x2.toFixed(1)} ${y2.toFixed(1)}`;
    return { ...n, path };
  });

  return (
    <svg
      className="account-flow"
      aria-hidden="true"
      viewBox="-270 -205 540 410"
      fill="none"
    >
      <defs>
        <radialGradient id="halo">
          <stop stopColor="var(--gold)" stopOpacity=".16" />
          <stop offset="1" stopColor="var(--gold-rich)" stopOpacity="0" />
        </radialGradient>
        <linearGradient id="foil" x2=".85" y2="1">
          <stop stopColor="var(--gold-rich)" />
          <stop offset=".35" stopColor="var(--gold)" />
          <stop
            offset=".48"
            stopColor="color-mix(in oklch, var(--gold), var(--paper) 35%)"
          />
          <stop offset=".65" stopColor="var(--gold)" />
          <stop offset="1" stopColor="var(--gold-rich)" />
        </linearGradient>
        <linearGradient id="enamel" x2=".35" y2="1">
          <stop stopColor="var(--panel-raised)" />
          <stop offset="1" stopColor="var(--ink)" />
        </linearGradient>
        <linearGradient id="filament">
          <stop stopColor="var(--gold-rich)" stopOpacity="0" />
          <stop offset=".32" stopColor="var(--gold-rich)" stopOpacity=".45" />
          <stop offset=".7" stopColor="var(--gold)" />
          <stop offset="1" stopColor="var(--gold)" stopOpacity="0" />
        </linearGradient>
      </defs>
      <circle r="138" fill="url(#halo)" className="aura" />
      <circle
        r="168"
        stroke="var(--gold-rich)"
        strokeOpacity=".12"
        strokeDasharray="2 7"
      />
      <circle
        r="206"
        stroke="var(--gold-rich)"
        strokeOpacity=".08"
        strokeDasharray="1 9"
      />
      {Array.from({ length: 32 }, (_, i) => (
        <path
          // biome-ignore lint/suspicious/noArrayIndexKey: static decorative list, never reordered
          key={i}
          className="thread"
          style={{ animationDelay: `-${i * 0.09}s` }}
          d={`M-1120 ${175 + i * 3} C-350 ${420 - i * 5} -285 ${-210 + i * 8} 0 0 S250 ${-250 + i * 5} 520 -175`}
          stroke="url(#filament)"
          strokeWidth=".7"
          opacity=".22"
        />
      ))}
      {Array.from({ length: 40 }, (_, i) => (
        <circle
          // biome-ignore lint/suspicious/noArrayIndexKey: static decorative list, never reordered
          key={i}
          className="spark"
          cx={((i * 137) % 530) - 265}
          cy={((i * i * 7 + 23 * i) % 380) - 190}
          r={i % 4 === 0 ? 1.7 : 0.85}
          fill="var(--gold-rich)"
          opacity=".6"
          style={{
            animationDelay: `-${i * 0.63}s`,
            animationDuration: `${5 + (i % 5)}s`,
          }}
        />
      ))}
      {nodes.map((node, i) => {
        const { Icon, x, y, label, id, path, left } = node;
        return (
          <g key={id}>
            <path d={path} stroke="var(--gold-rich)" strokeOpacity=".42" />
            <path
              className="signal"
              d={path}
              pathLength="100"
              stroke="var(--gold)"
              strokeWidth="2.2"
              strokeLinecap="round"
              strokeDasharray="18 100"
              style={{ animationDelay: `${(i % 2) * 3 + (left ? 0 : 1.2)}s` }}
            />
            <g transform={`translate(${x} ${y})`}>
              <g
                className="endpoint"
                style={{
                  animationDelay: `${(i % 2) * 3 + (left ? 0 : 2.1)}s`,
                }}
              >
                <rect
                  x="-29"
                  y="-29"
                  width="58"
                  height="58"
                  rx="8"
                  fill="url(#enamel)"
                  stroke="var(--gold-rich)"
                  strokeOpacity=".65"
                />
                <Icon
                  x="-13"
                  y="-13"
                  size={26}
                  strokeWidth={1.6}
                  color="var(--gold-rich)"
                />
              </g>
              <text
                y="49"
                textAnchor="middle"
                fill="var(--panel-muted)"
                fontSize="12.5"
                fontFamily="var(--font-mono)"
              >
                {label}
              </text>
            </g>
          </g>
        );
      })}
      <circle r="62" stroke="var(--gold-rich)" strokeOpacity=".32" />
      <circle
        className="dial"
        r="56"
        stroke="var(--gold-rich)"
        strokeWidth="4"
        strokeDasharray="1 6"
        opacity=".7"
      />
      <circle r="48" fill="var(--ink)" stroke="url(#foil)" />
      <circle
        r="43"
        fill="url(#enamel)"
        stroke="var(--gold-rich)"
        strokeOpacity=".5"
      />
      <g className="seal">
        <g transform="translate(-28.8 -28.8) scale(0.9)" fill="url(#foil)">
          <path
            id="mark"
            d="M16 8H48L50.5 10.5 41 20H20V41L10.5 50.5 8 48V16Z"
          />
          <use href="#mark" transform="rotate(180 32 32)" />
        </g>
      </g>
      <text
        y="80"
        textAnchor="middle"
        fill="var(--panel-text)"
        fontSize="12"
        letterSpacing="0.08em"
        fontFamily="var(--font-mono)"
        opacity=".85"
      >
        HERALD
      </text>
    </svg>
  );
}

function Divider() {
  return (
    <div className="flex items-center justify-center py-1 max-w-4xl mx-auto px-4">
      <div className="h-px flex-1 max-w-12 bg-(--rule)" />
      <div className="mx-3 w-1.5 h-1.5 bg-(--gold-rich) rotate-45" />
      <div className="h-px flex-1 max-w-12 bg-(--rule)" />
    </div>
  );
}

function TenantPreview({ zh }: { zh: boolean }) {
  return (
    <span className="grid gap-3">
      <span className="flex items-center justify-between text-xs">
        <span className="flex gap-2 items-center">
          <Shield size={15} className="text-(--gold)" />
          Atlas
          <span className="border-l border-(--edge) pl-2 text-(--panel-muted)">
            Orbit
          </span>
        </span>
        {zh ? "邮箱验证码" : "Email code"}
      </span>
      <span className="flex gap-1.5">
        {Array.from("729403", (digit, i) => (
          <span
            key={digit}
            className="demo-tile w-8 h-11 overflow-hidden font-mono text-lg"
          >
            <span
              className="otp-digit"
              style={{ animationDelay: `${i * 0.18}s` }}
            >
              {digit}
            </span>
          </span>
        ))}
      </span>
    </span>
  );
}

function RolePreview({ zh }: { zh: boolean }) {
  return (
    <span className="relative grid justify-items-center gap-7">
      <span className="demo-tile px-4 h-9">
        <Users size={16} />
        {zh ? "项目组" : "Project team"}
      </span>
      <svg
        aria-hidden="true"
        width="162"
        height="28"
        className="absolute top-9"
        fill="none"
        stroke="var(--edge)"
      >
        <path d="M81 0V28M1 28V14H161V28" />
        <path
          className="permission-path"
          d="M81 0V14H161V28"
          stroke="var(--gold)"
          pathLength="1"
        />
      </svg>
      <span className="flex gap-2">
        {[User, KeyRound, Shield].map((Icon, i) => (
          <span key={Icon.displayName} className="demo-tile w-18 h-10">
            <Icon size={15} />
            {(zh ? ["成员", "编辑", "管理"] : ["User", "Edit", "Admin"])[i]}
          </span>
        ))}
      </span>
    </span>
  );
}

function PaymentPreview({ zh }: { zh: boolean }) {
  return (
    <span className="relative w-50">
      <span className="demo-tile h-26 flex-col !items-start !justify-between p-4 -rotate-6 font-mono">
        <span className="flex w-full justify-between items-center">
          <CreditCard size={22} className="text-(--gold)" />
          PRO
        </span>
        <span className="text-sm tracking-widest">•••• 2048</span>
      </span>
      <span className="demo-tile demo-verified absolute -right-4 -bottom-1 px-3 py-2">
        <Check size={15} />
        {zh ? "订阅已生效" : "Plan active"}
      </span>
    </span>
  );
}

function CreditPreview({ zh }: { zh: boolean }) {
  return (
    <span className="grid gap-4 w-56">
      <span className="flex justify-between items-center text-xs">
        <span className="flex items-center gap-2">
          <Coins size={16} className="text-(--gold)" />
          {zh ? "积分用量" : "Credits used"}
        </span>
        <span className="font-mono">740 / 1,000</span>
      </span>
      <span className="flex items-end gap-1 h-16">
        {[
          25, 32, 14, 39, 51, 34, 48, 63, 50, 75, 62, 49, 58, 70, 86, 65, 93,
          100,
        ].map((v, i) => (
          <span
            key={v}
            className="credit-bar flex-1 bg-(--gold-rich)"
            style={{ height: `${v}%`, animationDelay: `${i * 0.07}s` }}
          />
        ))}
      </span>
    </span>
  );
}

function ConsentPreview({ zh }: { zh: boolean }) {
  return (
    <span className="relative grid gap-2 w-48">
      {["v1.0", "v2.0"].map((version) => (
        <span key={version} className="demo-tile px-3 h-11 first:opacity-50">
          <FileCheck size={17} />
          {zh ? "用户协议" : "Terms of service"}
          <span className="ml-auto font-mono">{version}</span>
        </span>
      ))}
      <span className="demo-tile demo-verified absolute -right-6 -bottom-3 size-8">
        <Check size={18} />
      </span>
    </span>
  );
}

function AgentPreview({ zh }: { zh: boolean }) {
  return (
    <span className="grid gap-3 w-56 font-mono text-xs">
      <span className="flex gap-2 items-center">
        <Bot size={20} className="text-(--gold)" /> MCP{" "}
        <span className="ml-auto text-(--panel-muted)">
          {zh ? "只读" : "READ ONLY"}
        </span>
      </span>
      <span className="demo-tile !block p-3">
        <span className="agent-query block whitespace-nowrap overflow-hidden">
          {zh ? "› 查询我的角色" : "› Show my roles"}
        </span>
        <span className="agent-reply block mt-2 text-(--gold)">
          → [ "editor" ]
        </span>
      </span>
    </span>
  );
}

function FeatureModule({
  preview,
  title,
  desc,
  bullets,
}: {
  preview: React.ReactNode;
  title: string;
  desc: string;
  bullets: string[];
}) {
  return (
    <article className="capability bg-(--panel) border border-white/5">
      <div className="capability-copy">
        <h3 className="text-xl font-semibold tracking-tight">{title}</h3>
        <p className="mt-2 text-(--panel-muted) text-sm leading-relaxed">
          {desc}
        </p>
        <ul className="mt-5 space-y-2 text-sm">
          {bullets.map((item) => (
            <li key={item} className="flex gap-3 items-start">
              <span
                aria-hidden="true"
                className="mt-2.5 w-2 h-px shrink-0 bg-(--gold-rich)"
              />
              {item}
            </li>
          ))}
        </ul>
      </div>
      <div className="feature-preview" aria-hidden="true">
        {preview}
      </div>
    </article>
  );
}

function CompareRow({
  label,
  herald,
  auth0,
  supabase,
  keycloak,
}: {
  label: string;
  herald: string;
  auth0: string;
  supabase: string;
  keycloak: string;
}) {
  return (
    <tr className="hover:bg-(--inset) transition-colors">
      <td className="px-6 py-5 font-semibold text-(--heading) border-r border-(--rule)">
        {label}
      </td>
      <td className="px-6 py-5 border-r border-(--rule)">
        <div className="flex items-center gap-2.5">
          <span className="w-1.5 h-1.5 rounded-full bg-(--gold-rich) shrink-0" />
          <span className="text-(--heading) font-medium">{herald}</span>
        </div>
      </td>
      <td className="px-6 py-5 border-r border-(--rule) text-(--muted)">
        {auth0}
      </td>
      <td className="px-6 py-5 border-r border-(--rule) text-(--muted)">
        {supabase}
      </td>
      <td className="px-6 py-5 text-(--muted)">{keycloak}</td>
    </tr>
  );
}

function FAQItem({ question, answer }: { question: string; answer: string }) {
  return (
    <details className="group border-b border-(--rule) open:border-(--gold-rich) transition-colors">
      <summary className="flex items-center justify-between gap-4 py-5 cursor-pointer list-none select-none">
        <span className="font-semibold text-(--heading)">{question}</span>
        <ChevronDown className="w-5 h-5 text-(--muted) group-open:rotate-180 transition-transform shrink-0" />
      </summary>
      <div className="pr-6 pb-5 text-(--muted) leading-relaxed text-sm">
        {answer}
      </div>
    </details>
  );
}
