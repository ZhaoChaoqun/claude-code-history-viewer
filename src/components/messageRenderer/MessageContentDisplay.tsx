import React, { useId } from "react";
import ReactMarkdown from "react-markdown";
import { Copy, FileText } from "lucide-react";
import { useTranslation } from "react-i18next";
import { CommandRenderer, ImageRenderer, TaskNotificationRenderer, hasTaskNotification } from "../contentRenderer";
import { isImageUrl, isBase64Image } from "../../utils/messageUtils";
import { TooltipButton } from "../../shared/TooltipButton";
import { HighlightedText } from "../common";
import { layout } from "@/components/renderers";
import { cn } from "@/lib/utils";
import { REMARK_PLUGINS, REHYPE_PLUGINS } from "@/lib/markdownPlugins";
import { Renderer } from "@/shared/RendererHeader";
import { isInjectedWrapperText } from "../MessageViewer/helpers/messageKinds";

interface MessageContentDisplayProps {
  content: string | null;
  messageType: string;
  searchQuery?: string;
  isCurrentMatch?: boolean;
  currentMatchIndex?: number; // 메시지 내에서 현재 활성화된 매치 인덱스
}

export const MessageContentDisplay: React.FC<MessageContentDisplayProps> = ({
  content,
  messageType,
  searchQuery = "",
  isCurrentMatch = false,
  currentMatchIndex = 0,
}) => {
  const { t } = useTranslation();
  const contentId = useId();

  if (!content) return null;

  // Context the client injected into the user turn (Codex's
  // `<environment_context>`, a lone `<system-reminder>` or
  // `<local-command-caveat>`): a collapsed card, not a speech bubble or a
  // command. While searching it is the plain bubble, so matches highlight.
  const injectedContext =
    messageType === "user" && typeof content === "string" && isInjectedWrapperText(content);

  if (typeof content === "string" && !injectedContext) {
    // Strip code blocks (``` ... ```) and inline code (` ... `) before testing
    // so that tags mentioned inside code examples don't trigger special renderers
    const contentWithoutCode = content
      .replace(/```[\s\S]*?```/g, "")
      .replace(/~~~[\s\S]*?~~~/g, "")
      .replace(/`[^`\n]*`/g, "");

    // Check for task-notification tags (agent task results)
    if (hasTaskNotification(contentWithoutCode)) {
      return <TaskNotificationRenderer text={content} />;
    }

    const hasCommandTags =
      /<command-name>[\s\S]*?<\/command-name>/.test(contentWithoutCode) ||
      /<command-message>[\s\S]*?<\/command-message>/.test(contentWithoutCode) ||
      /<command-args>[\s\S]*?<\/command-args>/.test(contentWithoutCode) ||
      /<local-command-caveat>[\s\S]*?<\/local-command-caveat>/.test(contentWithoutCode) ||
      /<[^>]*-stdout>[\s\S]*?<\/[^>]*>/.test(contentWithoutCode) ||
      /<[^>]*-stderr>[\s\S]*?<\/[^>]*>/.test(contentWithoutCode);

    if (hasCommandTags) {
      return <CommandRenderer text={content} />;
    }

    if (isImageUrl(content) || isBase64Image(content)) {
      return <ImageRenderer imageUrl={content.trim()} />;
    }
  }

  if (typeof content !== "string") {
    return null; // Or some other fallback for non-string content
  }

  if (injectedContext && !searchQuery) {
    return (
      <Renderer className="mb-3 bg-muted/50 border-border" expandKey="injected-context" defaultExpanded={false}>
        <Renderer.Header
          title={t("messageContentDisplay.injectedContext")}
          icon={<FileText className={cn(layout.iconSize, "text-muted-foreground")} />}
          titleClassName="text-muted-foreground"
        />
        <Renderer.Content>
          <div className="text-foreground whitespace-pre-wrap break-words text-body">{content}</div>
        </Renderer.Content>
      </Renderer>
    );
  }

  if (messageType === "user") {
    return (
      <div className="mb-3 flex justify-end">
        <div className="max-w-[85%] bg-accent text-accent-foreground rounded-2xl px-4 py-3 relative group">
          <div id={contentId} className={cn(
            "whitespace-pre-wrap break-words",
            "text-body"
          )}>
            {searchQuery ? (
              <HighlightedText
                text={content}
                searchQuery={searchQuery}
                isCurrentMatch={isCurrentMatch}
                currentMatchIndex={currentMatchIndex}
              />
            ) : (
              content
            )}
          </div>

          <div className="absolute top-1 right-1 opacity-0 group-hover:opacity-100 transition-opacity">
            <TooltipButton
              onClick={() => navigator.clipboard.writeText(content)}
              className="p-1 rounded-full transition-colors bg-accent/80 hover:bg-accent/60 text-accent-foreground"
              content={t("messageContentDisplay.copyMessage")}
            >
              <Copy className={layout.iconSizeSmall} />
            </TooltipButton>
          </div>
        </div>
      </div>
    );
  } else if (messageType === "assistant") {
    return (
      <div className="mb-3 flex justify-start">
        <div className="max-w-[95%] bg-secondary text-secondary-foreground rounded-2xl px-4 py-3 relative group border border-border">
          {/* 검색 중일 때는 plain text로 렌더링 (성능 + 하이라이팅) */}
          <div id={contentId}>
          {searchQuery ? (
            <div className={`whitespace-pre-wrap break-words text-body`}>
              <HighlightedText
                text={content}
                searchQuery={searchQuery}
                isCurrentMatch={isCurrentMatch}
                currentMatchIndex={currentMatchIndex}
              />
            </div>
          ) : (
            <div className={layout.prose}>
              <ReactMarkdown
                remarkPlugins={REMARK_PLUGINS}
                rehypePlugins={REHYPE_PLUGINS}
                skipHtml
              >
                {content}
              </ReactMarkdown>
            </div>
          )}
          </div>

          <div className="absolute top-1 right-1 opacity-0 group-hover:opacity-100 transition-opacity">
            <TooltipButton
              onClick={() => navigator.clipboard.writeText(content)}
              className="p-1 rounded-full transition-colors bg-muted hover:bg-muted/80 text-muted-foreground"
              content={t("messageContentDisplay.copyMessage")}
            >
              <Copy className={layout.iconSizeSmall} />
            </TooltipButton>
          </div>
        </div>
      </div>
    );
  }

  // Fallback for other message types like 'system'
  return (
    <div className={layout.prose}>
      <div className="whitespace-pre-wrap text-foreground">
        {searchQuery ? (
          <HighlightedText
            text={content}
            searchQuery={searchQuery}
            isCurrentMatch={isCurrentMatch}
            currentMatchIndex={currentMatchIndex}
          />
        ) : (
          content
        )}
      </div>
    </div>
  );
};
