module.exports.register = (ctx) => {
    const comments = ctx.GetService("Comments");
    ctx.AddMcpTool({
        name: "add_review_comment",
        description:
            "Record one review finding. For local branch or working tree reviews, omit review to use the originating session. No attachment or open panel is needed. Local findings can target any repository file or line. Hosted snapshots require the supplied review reference and accept general or in-hunk inline findings.",
        inputSchema: {
            type: "object",
            properties: {
                review: { type: "string", description: "Omit for local reviews. Required for hosted snapshots." },
                severity: { type: "string", enum: ["info", "warning", "critical"] },
                body: { type: "string", minLength: 1 },
                placement: {
                    type: "object",
                    properties: {
                        kind: { type: "string", enum: ["general", "file", "inline"] },
                        path: {
                            type: "string",
                            description: "Repository-relative file path for file and inline findings.",
                        },
                        side: { type: "string", enum: ["old", "new"] },
                        startLine: { type: "integer", minimum: 1 },
                        excerpt: { type: "string", description: "Include the exact source lines only for local inline findings, especially when the panel is closed." },
                        endLine: { type: "integer", minimum: 1, description: "Inclusive; defaults to startLine." },
                    },
                    required: ["kind"],
                    additionalProperties: false,
                },
            },
            required: ["severity", "body", "placement"],
            additionalProperties: false,
        },
        call: async (args, context) => ({
            id: await comments.ReviewAddAsync(context.sessionId, args.review, args.body, args.placement, args.severity),
        }),
    });
};
